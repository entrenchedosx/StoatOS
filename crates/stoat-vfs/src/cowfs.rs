//! Stoat COW FS v2: checksummed block files with alternating metadata commits.
//!
//! This format deliberately keeps bounded metadata in memory, while file data
//! stays on disk. Updates allocate new 4 KiB blocks, flush data and inactive
//! metadata, then publish a checksummed superblock. Allocation protects blocks
//! referenced by either accepted generation. It is not a general power-loss
//! guarantee: real controller cache behaviour and torn sectors remain untested.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::fs::{DirEntry, FileSystem, Metadata, NodeKind, SpaceInfo};
use crate::path;
use crate::ramfs::RamFs;
use crate::snapshot::{BlockDevice, SECTOR_SIZE, SnapshotFs, crc32};
use crate::{Result, VfsError};

pub const BLOCK_SIZE: usize = 4096;
pub const METADATA_BYTES: usize = 512 * 1024;
const META_SECTORS: u64 = (METADATA_BYTES / SECTOR_SIZE) as u64;
const DATA_START: u64 = 8 + 2 * META_SECTORS;
const MAX_SECTORS: u64 = 2 * 1024 * 1024; // 1 GiB, bounded mount/allocation work.
const MAX_NODES: usize = 4096;
const MAGIC: &[u8; 8] = b"STOACOW2";
const LEGACY_MAGIC: &[u8; 8] = b"TIGRCOW2";

#[derive(Clone, Copy, Default, Debug)]
struct BlockRef {
    /// One-based data block index. Zero represents an unallocated zero page.
    block: u32,
    checksum: u32,
}

#[derive(Clone, Debug)]
struct Node {
    kind: NodeKind,
    size: u64,
    blocks: Vec<BlockRef>,
}

type Tree = BTreeMap<String, Node>;

/// Bounded native block filesystem, not FAT32. Paths are UTF-8, with no links,
/// permissions, timestamps, open handles or concurrent mount support.
pub struct CowFs<D: BlockDevice> {
    device: RefCell<D>,
    tree: Tree,
    previous: Tree,
    generation: u64,
    active: usize,
    blocks: u32,
    sectors: u64,
    poisoned: bool,
}

/// Selects the existing v1 compatibility format or v2 without rewriting a
/// known volume. A completely zero-filled disk can become a new v2 filesystem;
/// unknown nonzero data anywhere in an unformatted volume is rejected.
pub fn mount<D: BlockDevice + 'static>(mut device: D, seed: RamFs) -> Result<Box<dyn FileSystem>> {
    let mut first = [0; SECTOR_SIZE];
    let mut middle = [0; SECTOR_SIZE];
    device.read_sector(0, &mut first)?;
    device.read_sector(device.sector_count() / 2, &mut middle)?;
    if crate::snapshot::has_magic(&first) || crate::snapshot::has_magic(&middle) {
        return Ok(Box::new(SnapshotFs::mount(device, seed)?));
    }
    Ok(Box::new(CowFs::mount(device, seed)?))
}

impl<D: BlockDevice> CowFs<D> {
    pub fn mount(mut device: D, seed: RamFs) -> Result<Self> {
        let sectors = device.sector_count();
        if !(DATA_START + 32..=MAX_SECTORS).contains(&sectors) {
            return Err(VfsError::NoSpace);
        }
        let blocks = ((sectors - DATA_START) / 8) as u32;
        let mut accepted: Vec<(u64, usize, Tree)> = Vec::new();
        let mut blank = true;
        for slot in 0..2 {
            let mut header = [0; SECTOR_SIZE];
            device.read_sector(slot as u64, &mut header)?;
            blank &= header.iter().all(|&b| b == 0);
            if let Some((generation, length, checksum)) = decode_header(&header, sectors) {
                let mut bytes = vec![0; length.div_ceil(SECTOR_SIZE) * SECTOR_SIZE];
                let failed = device.read_sectors(metadata_start(slot), &mut bytes).is_err();
                if !failed
                    && crc32(&bytes[..length]) == checksum
                    && let Ok(tree) = decode_tree(&bytes[..length], blocks)
                {
                    accepted.push((generation, slot, tree));
                }
            }
        }
        accepted.sort_by_key(|(generation, _, _)| *generation);
        if let Some((generation, active, tree)) = accepted.pop() {
            let previous = accepted.pop().map(|(_, _, t)| t).unwrap_or_default();
            return Ok(Self { device: RefCell::new(device), tree, previous, generation, active, blocks, sectors, poisoned: false });
        }
        // Also inspect the legacy second header so a damaged v1 first header
        // cannot be mistaken for an unused disk.
        let mut legacy = [0; SECTOR_SIZE];
        device.read_sector(sectors / 2, &mut legacy)?;
        if !blank || legacy.iter().any(|&b| b != 0) {
            return Err(VfsError::Io);
        }
        // Headers alone cannot prove blank media: an unknown format could keep
        // its signature elsewhere. This one-time format scan is intentionally
        // conservative; host image tooling can preformat to avoid boot latency.
        let mut sector = 2;
        while sector < sectors {
            let mut bytes = [0; BLOCK_SIZE];
            let count = (sectors - sector).min(8) as usize * SECTOR_SIZE;
            device.read_sectors(sector, &mut bytes[..count])?;
            if bytes[..count].iter().any(|&b| b != 0) {
                return Err(VfsError::Io);
            }
            sector += (count / SECTOR_SIZE) as u64;
        }
        let mut fs = Self {
            device: RefCell::new(device),
            tree: Tree::new(),
            previous: Tree::new(),
            generation: 0,
            active: 1,
            blocks,
            sectors,
            poisoned: false,
        };
        fs.commit(Tree::new())?;
        fs.seed(&seed, "/")?;
        Ok(fs)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn seed(&mut self, seed: &RamFs, parent: &str) -> Result<()> {
        for entry in seed.read_dir(parent)? {
            let child = path::join(parent, &entry.name);
            if entry.kind == NodeKind::Directory {
                self.create_dir(&child)?;
                self.seed(seed, &child)?;
            } else {
                self.write_file(&child, &seed.read_file(&child)?)?;
            }
        }
        Ok(())
    }

    fn node(&self, name: &str) -> Result<&Node> {
        self.tree.get(name).ok_or_else(|| {
            if path::components(name)
                .scan(String::new(), |prefix, part| {
                    prefix.push('/');
                    prefix.push_str(part);
                    Some(prefix.clone())
                })
                .any(|p| self.tree.get(&p).is_some_and(|n| n.kind == NodeKind::File))
            {
                VfsError::NotADirectory
            } else {
                VfsError::NotFound
            }
        })
    }

    fn validate_parent(&self, name: &str) -> Result<()> {
        if path::normalize("/", name)? != name {
            return Err(VfsError::InvalidPath);
        }
        let (parent, _) = path::split_parent(name).ok_or(VfsError::IsADirectory)?;
        if parent != "/" && self.node(parent)?.kind != NodeKind::Directory {
            return Err(VfsError::NotADirectory);
        }
        Ok(())
    }

    fn check_writable(&self) -> Result<()> {
        if self.poisoned { Err(VfsError::Io) } else { Ok(()) }
    }

    fn used(&self) -> Vec<bool> {
        let mut used = vec![false; self.blocks as usize + 1];
        used[0] = true;
        for tree in [&self.tree, &self.previous] {
            for node in tree.values() {
                for block in &node.blocks {
                    used[block.block as usize] = true;
                }
            }
        }
        used
    }

    fn read_block(&self, block: BlockRef, output: &mut [u8; BLOCK_SIZE]) -> Result<()> {
        if block.block == 0 {
            output.fill(0);
            return Ok(());
        }
        if block.block > self.blocks {
            return Err(VfsError::Io);
        }
        let first = DATA_START + (block.block as u64 - 1) * 8;
        self.device.borrow_mut().read_sectors(first, output)?;
        if crc32(output) != block.checksum {
            return Err(VfsError::Io);
        }
        Ok(())
    }

    fn write_block(&mut self, block: u32, bytes: &[u8; BLOCK_SIZE]) -> Result<BlockRef> {
        let first = DATA_START + (block as u64 - 1) * 8;
        let result = self.device.get_mut().write_sectors(first, bytes);
        if let Err(e) = result {
            self.poisoned = true;
            return Err(e);
        }
        Ok(BlockRef { block, checksum: crc32(bytes) })
    }

    /// Writes several physical blocks that are consecutive on disk in one
    /// transfer. `first_block` is one-based; `bytes` is a whole number of
    /// blocks and starts at the first one.
    fn write_blocks(&mut self, first_block: u32, bytes: &[u8]) -> Result<()> {
        let first = DATA_START + (first_block as u64 - 1) * 8;
        if let Err(e) = self.device.get_mut().write_sectors(first, bytes) {
            self.poisoned = true;
            return Err(e);
        }
        Ok(())
    }

    /// Publishes a prepared tree only after both ordered flushes succeed.
    fn commit(&mut self, candidate: Tree) -> Result<()> {
        self.check_writable()?;
        let mut bytes = encode_tree(&candidate)?;
        let length = bytes.len();
        let metadata_checksum = crc32(&bytes);
        bytes.resize(length.div_ceil(SECTOR_SIZE) * SECTOR_SIZE, 0);
        let generation = self.generation.checked_add(1).ok_or(VfsError::NoSpace)?;
        let slot = 1 - self.active;
        let result = (|| {
            let device = self.device.get_mut();
            device.write_sectors(metadata_start(slot), &bytes)?;
            // Data and metadata are stable before publishing their reference.
            device.flush()?;
            let mut header = [0; SECTOR_SIZE];
            header[..8].copy_from_slice(MAGIC);
            header[8..12].copy_from_slice(&2u32.to_le_bytes());
            header[16..24].copy_from_slice(&generation.to_le_bytes());
            header[24..32].copy_from_slice(&self.sectors.to_le_bytes());
            header[32..36].copy_from_slice(&(length as u32).to_le_bytes());
            header[36..40].copy_from_slice(&metadata_checksum.to_le_bytes());
            header[40..48].copy_from_slice(&DATA_START.to_le_bytes());
            header[48..52].copy_from_slice(&(BLOCK_SIZE as u32).to_le_bytes());
            let checksum = crc32(&header[..52]);
            header[52..56].copy_from_slice(&checksum.to_le_bytes());
            device.write_sector(slot as u64, &header)?;
            device.flush()
        })();
        if let Err(e) = result {
            self.poisoned = true;
            return Err(e);
        }
        self.previous = core::mem::replace(&mut self.tree, candidate);
        self.active = slot;
        self.generation = generation;
        Ok(())
    }

    fn write_range(&mut self, name: &str, data: &[u8], offset: u64, replace: bool) -> Result<usize> {
        self.check_writable()?;
        self.validate_parent(name)?;
        let mut node = match self.tree.get(name) {
            Some(n) if n.kind == NodeKind::Directory => return Err(VfsError::IsADirectory),
            Some(n) if !replace => n.clone(),
            _ => Node { kind: NodeKind::File, size: 0, blocks: Vec::new() },
        };
        let end = offset.checked_add(data.len() as u64).ok_or(VfsError::NoSpace)?;
        if end > self.blocks as u64 * BLOCK_SIZE as u64 {
            return Err(VfsError::NoSpace);
        }
        let size = node.size.max(end);
        let count = size.div_ceil(BLOCK_SIZE as u64) as usize;
        node.blocks.resize(count, BlockRef::default());
        let first = offset as usize / BLOCK_SIZE;
        let last = (end as usize).div_ceil(BLOCK_SIZE);
        let used = self.used();
        let needed = if data.is_empty() { 0 } else { last - first };
        let free: Vec<u32> = used.iter().enumerate().filter(|(_, taken)| !**taken).take(needed).map(|(i, _)| i as u32).collect();
        if free.len() < needed {
            return Err(VfsError::NoSpace);
        }
        // Preflight metadata size before writing any data sectors.
        node.size = size;
        let mut candidate = self.tree.clone();
        candidate.insert(name.to_string(), node.clone());
        encode_tree(&candidate)?;
        if !data.is_empty() {
            let offset = offset as usize;
            let end = end as usize;
            let mut logical = first;
            while logical < last {
                let physical = free[logical - first];
                let block_start = logical * BLOCK_SIZE;
                let from = block_start.max(offset);
                let to = (block_start + BLOCK_SIZE).min(end);
                if from == block_start && to == block_start + BLOCK_SIZE {
                    // Fully overwritten blocks whose physical neighbours are
                    // consecutive share one transfer. This is the common shape
                    // of a sequential write, where allocation walks the free
                    // list in order.
                    let mut run = 1;
                    while logical + run < last {
                        let next_physical = free[logical - first + run];
                        let next_start = (logical + run) * BLOCK_SIZE;
                        if next_physical != physical + run as u32 || next_start < offset || next_start + BLOCK_SIZE > end {
                            break;
                        }
                        run += 1;
                    }
                    let data_start = block_start - offset;
                    let bytes = run * BLOCK_SIZE;
                    self.write_blocks(physical, &data[data_start..data_start + bytes])?;
                    for index in 0..run {
                        let at = data_start + index * BLOCK_SIZE;
                        node.blocks[logical + index] =
                            BlockRef { block: physical + index as u32, checksum: crc32(&data[at..at + BLOCK_SIZE]) };
                    }
                    logical += run;
                } else {
                    let mut bytes = [0; BLOCK_SIZE];
                    self.read_block(node.blocks[logical], &mut bytes)?;
                    bytes[from - block_start..to - block_start].copy_from_slice(&data[from - offset..to - offset]);
                    node.blocks[logical] = self.write_block(physical, &bytes)?;
                    logical += 1;
                }
            }
        }
        candidate.insert(name.to_string(), node);
        self.commit(candidate)?;
        Ok(data.len())
    }
}

fn metadata_start(slot: usize) -> u64 {
    8 + slot as u64 * META_SECTORS
}

fn decode_header(h: &[u8; SECTOR_SIZE], sectors: u64) -> Option<(u64, usize, u32)> {
    let u32_at = |n| u32::from_le_bytes(h[n..n + 4].try_into().unwrap());
    let u64_at = |n| u64::from_le_bytes(h[n..n + 8].try_into().unwrap());
    let length = u32_at(32) as usize;
    if (&h[..8] != MAGIC && &h[..8] != LEGACY_MAGIC)
        || u32_at(8) != 2
        || u64_at(16) == 0
        || u64_at(24) != sectors
        || u64_at(40) != DATA_START
        || u32_at(48) != BLOCK_SIZE as u32
        || crc32(&h[..52]) != u32_at(52)
        || !(8..=METADATA_BYTES).contains(&length)
    {
        return None;
    }
    Some((u64_at(16), length, u32_at(36)))
}

fn encode_tree(tree: &Tree) -> Result<Vec<u8>> {
    if tree.len() > MAX_NODES {
        return Err(VfsError::NoSpace);
    }
    let needed = tree.iter().try_fold(8usize, |len, (name, node)| {
        len.checked_add(15 + name.len()).and_then(|len| len.checked_add(node.blocks.len().checked_mul(8)?)).ok_or(VfsError::NoSpace)
    })?;
    if needed > METADATA_BYTES {
        return Err(VfsError::NoSpace);
    }
    let mut bytes = Vec::with_capacity(needed);
    bytes.extend_from_slice(b"TMD2");
    bytes.extend_from_slice(&(tree.len() as u32).to_le_bytes());
    for (name, node) in tree {
        bytes.push(if node.kind == NodeKind::File { 1 } else { 2 });
        bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&node.size.to_le_bytes());
        bytes.extend_from_slice(&(node.blocks.len() as u32).to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
        for block in &node.blocks {
            bytes.extend_from_slice(&block.block.to_le_bytes());
            bytes.extend_from_slice(&block.checksum.to_le_bytes());
        }
    }
    Ok(bytes)
}

fn decode_tree(bytes: &[u8], blocks: u32) -> Result<Tree> {
    struct Cursor<'a> {
        bytes: &'a [u8],
        at: usize,
    }
    impl<'a> Cursor<'a> {
        fn take(&mut self, count: usize) -> Result<&'a [u8]> {
            let end = self.at.checked_add(count).ok_or(VfsError::Io)?;
            let part = self.bytes.get(self.at..end).ok_or(VfsError::Io)?;
            self.at = end;
            Ok(part)
        }
        fn u32(&mut self) -> Result<u32> {
            Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
        }
    }
    let mut input = Cursor { bytes, at: 0 };
    if input.take(4)? != b"TMD2" {
        return Err(VfsError::Io);
    }
    let count = input.u32()? as usize;
    if count > MAX_NODES {
        return Err(VfsError::Io);
    }
    let mut tree = Tree::new();
    let mut allocated = BTreeSet::new();
    for _ in 0..count {
        let kind = match input.take(1)?[0] {
            1 => NodeKind::File,
            2 => NodeKind::Directory,
            _ => return Err(VfsError::Io),
        };
        let length = u16::from_le_bytes(input.take(2)?.try_into().unwrap()) as usize;
        let size = u64::from_le_bytes(input.take(8)?.try_into().unwrap());
        let count = input.u32()? as usize;
        if size > blocks as u64 * BLOCK_SIZE as u64
            || count > blocks as usize
            || (kind == NodeKind::Directory && (size != 0 || count != 0))
            || (kind == NodeKind::File && count != size.div_ceil(BLOCK_SIZE as u64) as usize)
        {
            return Err(VfsError::Io);
        }
        let name = core::str::from_utf8(input.take(length)?).map_err(|_| VfsError::Io)?;
        if name == "/" || path::normalize("/", name).map_err(|_| VfsError::Io)? != name {
            return Err(VfsError::Io);
        }
        let mut refs = Vec::with_capacity(count);
        for _ in 0..count {
            let block = input.u32()?;
            let checksum = input.u32()?;
            if block > blocks || (block == 0 && checksum != 0) || (block != 0 && !allocated.insert(block)) {
                return Err(VfsError::Io);
            }
            refs.push(BlockRef { block, checksum });
        }
        if tree.insert(name.to_string(), Node { kind, size, blocks: refs }).is_some() {
            return Err(VfsError::Io);
        }
    }
    if input.at != bytes.len() {
        return Err(VfsError::Io);
    }
    for name in tree.keys() {
        let (parent, _) = path::split_parent(name).ok_or(VfsError::Io)?;
        if parent != "/" && !tree.get(parent).is_some_and(|n| n.kind == NodeKind::Directory) {
            return Err(VfsError::Io);
        }
    }
    Ok(tree)
}

impl<D: BlockDevice> FileSystem for CowFs<D> {
    fn name(&self) -> &str {
        "stoat-cow-v2"
    }
    fn metadata(&self, name: &str) -> Result<Metadata> {
        if name == "/" {
            return Ok(Metadata { kind: NodeKind::Directory, size: 0, read_only: false });
        }
        let node = self.node(name)?;
        Ok(Metadata { kind: node.kind, size: node.size, read_only: false })
    }
    fn read_dir(&self, name: &str) -> Result<Vec<DirEntry>> {
        if self.metadata(name)?.kind != NodeKind::Directory {
            return Err(VfsError::NotADirectory);
        }
        Ok(self
            .tree
            .iter()
            .filter_map(|(child, node)| {
                let (parent, basename) = path::split_parent(child)?;
                (parent == name).then(|| DirEntry { name: basename.to_string(), kind: node.kind, size: node.size })
            })
            .collect())
    }
    fn read_file(&self, name: &str) -> Result<Vec<u8>> {
        let metadata = self.metadata(name)?;
        if metadata.kind != NodeKind::File {
            return Err(VfsError::IsADirectory);
        }
        // A corrupt tree can claim a file up to the whole data area. Report
        // exhaustion instead of aborting the kernel on an infallible `vec!`.
        let size = usize::try_from(metadata.size).map_err(|_| VfsError::NoSpace)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| VfsError::NoSpace)?;
        bytes.resize(size, 0);
        self.read_at(name, &mut bytes, 0)?;
        Ok(bytes)
    }
    fn read_at(&self, name: &str, output: &mut [u8], offset: u64) -> Result<usize> {
        if name == "/" {
            return Err(VfsError::IsADirectory);
        }
        let node = self.node(name)?;
        if node.kind != NodeKind::File {
            return Err(VfsError::IsADirectory);
        }
        let count = output.len().min(node.size.saturating_sub(offset) as usize);
        let mut done = 0;
        while done < count {
            let pos = offset as usize + done;
            let logical = pos / BLOCK_SIZE;
            let within = pos % BLOCK_SIZE;
            if within == 0 && count - done >= BLOCK_SIZE {
                // Sequential files keep their blocks consecutive on disk. Read
                // the whole run in one device request instead of one per block;
                // every block still gets its own CRC check.
                let max_blocks = (count - done) / BLOCK_SIZE;
                let mut run = 0usize;
                let mut next = 0u32;
                while run < max_blocks && logical + run < node.blocks.len() {
                    let block = node.blocks[logical + run].block;
                    if block == 0 || block > self.blocks || (run > 0 && block != next) {
                        break;
                    }
                    next = block + 1;
                    run += 1;
                }
                if run >= 2 {
                    let first = node.blocks[logical].block;
                    let sector = DATA_START + (u64::from(first) - 1) * 8;
                    let bytes = run * BLOCK_SIZE;
                    self.device.borrow_mut().read_sectors(sector, &mut output[done..done + bytes])?;
                    for index in 0..run {
                        let at = done + index * BLOCK_SIZE;
                        if crc32(&output[at..at + BLOCK_SIZE]) != node.blocks[logical + index].checksum {
                            return Err(VfsError::Io);
                        }
                    }
                    done += bytes;
                    continue;
                }
            }
            let n = (BLOCK_SIZE - within).min(count - done);
            let mut bytes = [0; BLOCK_SIZE];
            self.read_block(node.blocks[logical], &mut bytes)?;
            output[done..done + n].copy_from_slice(&bytes[within..within + n]);
            done += n;
        }
        Ok(count)
    }
    fn write_file(&mut self, name: &str, data: &[u8]) -> Result<()> {
        self.write_range(name, data, 0, true).map(|_| ())
    }
    fn write_at(&mut self, name: &str, data: &[u8], offset: u64) -> Result<usize> {
        self.write_range(name, data, offset, false)
    }
    fn append_file(&mut self, name: &str, data: &[u8]) -> Result<()> {
        let offset = match self.metadata(name) {
            Ok(m) => m.size,
            Err(VfsError::NotFound) => 0,
            Err(e) => return Err(e),
        };
        self.write_at(name, data, offset).map(|_| ())
    }
    fn truncate(&mut self, name: &str, size: u64) -> Result<()> {
        self.check_writable()?;
        if size > self.blocks as u64 * BLOCK_SIZE as u64 {
            return Err(VfsError::NoSpace);
        }
        if name == "/" {
            return Err(VfsError::IsADirectory);
        }
        let mut node = self.node(name)?.clone();
        if node.kind != NodeKind::File {
            return Err(VfsError::IsADirectory);
        }
        if size == node.size {
            return Ok(());
        }
        // A shrunk tail must be zero on later extension. COW the last block.
        let tail = size as usize % BLOCK_SIZE;
        if size < node.size && tail != 0 {
            let logical = size as usize / BLOCK_SIZE;
            if node.blocks[logical].block != 0 {
                let used = self.used();
                let free = used.iter().position(|&u| !u).ok_or(VfsError::NoSpace)? as u32;
                let mut bytes = [0; BLOCK_SIZE];
                self.read_block(node.blocks[logical], &mut bytes)?;
                bytes[tail..].fill(0);
                node.blocks[logical] = self.write_block(free, &bytes)?;
            }
        }
        node.size = size;
        node.blocks.resize(size.div_ceil(BLOCK_SIZE as u64) as usize, BlockRef::default());
        let mut candidate = self.tree.clone();
        candidate.insert(name.to_string(), node);
        self.commit(candidate)
    }
    fn create_dir(&mut self, name: &str) -> Result<()> {
        self.check_writable()?;
        if name == "/" || self.tree.contains_key(name) {
            return Err(VfsError::AlreadyExists);
        }
        self.validate_parent(name)?;
        let mut candidate = self.tree.clone();
        candidate.insert(name.to_string(), Node { kind: NodeKind::Directory, size: 0, blocks: Vec::new() });
        self.commit(candidate)
    }
    fn remove(&mut self, name: &str) -> Result<()> {
        self.check_writable()?;
        if name == "/" {
            return Err(VfsError::Busy);
        }
        let node = self.node(name)?;
        if node.kind == NodeKind::Directory && !self.read_dir(name)?.is_empty() {
            return Err(VfsError::DirectoryNotEmpty);
        }
        let mut candidate = self.tree.clone();
        candidate.remove(name);
        self.commit(candidate)
    }
    fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        self.check_writable()?;
        if old == "/" || new == "/" {
            return Err(VfsError::Busy);
        }
        self.node(old)?;
        if old == new {
            return Ok(());
        }
        self.validate_parent(new)?;
        if let Some(destination) = self.tree.get(new) {
            if destination.kind == NodeKind::Directory {
                return Err(VfsError::AlreadyExists);
            }
            if self.node(old)?.kind == NodeKind::Directory {
                return Err(VfsError::IsADirectory);
            }
        }
        if new.starts_with(old) && new.as_bytes().get(old.len()) == Some(&b'/') {
            return Err(VfsError::InvalidPath);
        }
        let mut candidate = Tree::new();
        for (name, node) in &self.tree {
            if name == new {
                continue;
            }
            let target = if name == old || (name.starts_with(old) && name.as_bytes().get(old.len()) == Some(&b'/')) {
                let mut target = new.to_string();
                target.push_str(&name[old.len()..]);
                if target.len() > path::MAX_PATH {
                    return Err(VfsError::InvalidPath);
                }
                target
            } else {
                name.clone()
            };
            candidate.insert(target, node.clone());
        }
        self.commit(candidate)
    }
    fn sync(&mut self) -> Result<()> {
        self.check_writable()?;
        let result = self.device.get_mut().flush();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
    fn space(&self) -> Result<SpaceInfo> {
        // Include the recovery generation and metadata overhead in used bytes:
        // these blocks are intentionally unavailable to new transactions.
        let allocated = self.used().iter().skip(1).filter(|&&used| used).count() as u64;
        Ok(SpaceInfo {
            total_bytes: self.sectors * SECTOR_SIZE as u64,
            used_bytes: DATA_START * SECTOR_SIZE as u64 + allocated * BLOCK_SIZE as u64,
            persistent: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct Disk {
        bytes: Arc<Mutex<Vec<[u8; SECTOR_SIZE]>>>,
        writes: usize,
        fail_after: Option<usize>,
        flushes: usize,
        fail_flush: Option<usize>,
        /// Largest single sector transfer the filesystem asked for.
        max_write_bytes: usize,
        max_read_bytes: usize,
    }
    impl Disk {
        fn new(mib: usize) -> Self {
            Self {
                bytes: Arc::new(Mutex::new(vec![[0; SECTOR_SIZE]; mib * 1024 * 1024 / SECTOR_SIZE])),
                writes: 0,
                fail_after: None,
                flushes: 0,
                fail_flush: None,
                max_write_bytes: 0,
                max_read_bytes: 0,
            }
        }
        fn fork(&self) -> Self {
            Self {
                bytes: Arc::new(Mutex::new(self.bytes.lock().unwrap().clone())),
                writes: 0,
                fail_after: None,
                flushes: 0,
                fail_flush: None,
                max_write_bytes: 0,
                max_read_bytes: 0,
            }
        }
    }
    impl BlockDevice for Disk {
        fn sector_count(&self) -> u64 {
            self.bytes.lock().unwrap().len() as u64
        }
        fn read_sector(&mut self, sector: u64, output: &mut [u8; SECTOR_SIZE]) -> Result<()> {
            *output = *self.bytes.lock().unwrap().get(sector as usize).ok_or(VfsError::Io)?;
            Ok(())
        }
        fn write_sector(&mut self, sector: u64, bytes: &[u8; SECTOR_SIZE]) -> Result<()> {
            if self.fail_after.is_some_and(|limit| self.writes >= limit) {
                return Err(VfsError::Io);
            }
            self.writes += 1;
            *self.bytes.lock().unwrap().get_mut(sector as usize).ok_or(VfsError::Io)? = *bytes;
            Ok(())
        }
        fn read_sectors(&mut self, sector: u64, data: &mut [u8]) -> Result<()> {
            if !data.len().is_multiple_of(SECTOR_SIZE)
                || sector.checked_add((data.len() / SECTOR_SIZE) as u64).is_none_or(|end| end > self.sector_count())
            {
                return Err(VfsError::Io);
            }
            self.max_read_bytes = self.max_read_bytes.max(data.len());
            for (i, part) in data.as_chunks_mut::<SECTOR_SIZE>().0.iter_mut().enumerate() {
                self.read_sector(sector + i as u64, part)?;
            }
            Ok(())
        }
        fn write_sectors(&mut self, sector: u64, data: &[u8]) -> Result<()> {
            if !data.len().is_multiple_of(SECTOR_SIZE)
                || sector.checked_add((data.len() / SECTOR_SIZE) as u64).is_none_or(|end| end > self.sector_count())
            {
                return Err(VfsError::Io);
            }
            self.max_write_bytes = self.max_write_bytes.max(data.len());
            for (i, part) in data.as_chunks::<SECTOR_SIZE>().0.iter().enumerate() {
                self.write_sector(sector + i as u64, part)?;
            }
            Ok(())
        }
        fn flush(&mut self) -> Result<()> {
            self.flushes += 1;
            if self.fail_flush == Some(self.flushes) { Err(VfsError::Io) } else { Ok(()) }
        }
    }

    #[test]
    fn more_than_four_mib_is_on_disk_and_survives_remount() {
        let disk = Disk::new(64);
        let mut fs = CowFs::mount(disk.clone(), RamFs::new()).unwrap();
        fs.create_dir("/Documents").unwrap();
        let bytes: Vec<u8> = (0usize..6 * 1024 * 1024 + 33).map(|i| (i.wrapping_mul(31) ^ (i >> 12)) as u8).collect();
        fs.write_file("/Documents/large.bin", &bytes).unwrap();
        fs.write_at("/Documents/large.bin", b"boundary", 4093).unwrap();
        fs.sync().unwrap();
        assert_eq!(fs.tree["/Documents/large.bin"].blocks.len(), bytes.len().div_ceil(BLOCK_SIZE));
        assert!(fs.space().unwrap().used_bytes > 6 * 1024 * 1024);
        assert_eq!(fs.space().unwrap().total_bytes, 64 * 1024 * 1024);
        drop(fs);
        let fs = CowFs::mount(disk, RamFs::new()).unwrap();
        let mut expected = bytes;
        expected[4093..4101].copy_from_slice(b"boundary");
        assert_eq!(fs.read_file("/Documents/large.bin").unwrap(), expected);
        let mut prefix = [0; 19];
        assert_eq!(fs.read_at("/Documents/large.bin", &mut prefix, u64::MAX).unwrap(), 0);
        assert_eq!(fs.read_at("/Documents/large.bin", &mut prefix, expected.len() as u64 - 3).unwrap(), 3);
        assert_eq!(&prefix[..3], &expected[expected.len() - 3..]);
    }

    #[test]
    fn sparse_growth_truncation_rename_and_deletion_are_persistent() {
        let disk = Disk::new(8);
        let mut fs = CowFs::mount(disk.clone(), RamFs::new()).unwrap();
        fs.create_dir("/a").unwrap();
        fs.create_dir("/a/b").unwrap();
        fs.write_at("/a/b/f", b"abc", 2 * BLOCK_SIZE as u64 + 5).unwrap();
        let bytes = fs.read_file("/a/b/f").unwrap();
        assert!(bytes[..2 * BLOCK_SIZE + 5].iter().all(|&b| b == 0));
        assert_eq!(&bytes[2 * BLOCK_SIZE + 5..], b"abc");
        fs.truncate("/a/b/f", 2 * BLOCK_SIZE as u64 + 6).unwrap();
        fs.truncate("/a/b/f", 3 * BLOCK_SIZE as u64).unwrap();
        let bytes = fs.read_file("/a/b/f").unwrap();
        assert_eq!(bytes[2 * BLOCK_SIZE + 5], b'a');
        assert!(bytes[2 * BLOCK_SIZE + 6..].iter().all(|&b| b == 0));
        fs.rename("/a", "/renamed").unwrap();
        assert_eq!(fs.read_file("/a/b/f"), Err(VfsError::NotFound));
        assert_eq!(fs.remove("/renamed"), Err(VfsError::DirectoryNotEmpty));
        assert_eq!(fs.rename("/renamed", "/renamed/b/new"), Err(VfsError::InvalidPath));
        fs.write_file("/target", b"old").unwrap();
        fs.rename("/renamed/b/f", "/target").unwrap();
        fs.remove("/renamed/b").unwrap();
        fs.remove("/renamed").unwrap();
        drop(fs);
        let fs = CowFs::mount(disk, RamFs::new()).unwrap();
        assert_eq!(fs.read_dir("/").unwrap().len(), 1);
        assert_eq!(fs.metadata("/target").unwrap().size, 3 * BLOCK_SIZE as u64);
    }

    #[test]
    fn every_interrupted_sector_write_retains_the_accepted_generation() {
        let base = Disk::new(4);
        let mut fs = CowFs::mount(base.clone(), RamFs::new()).unwrap();
        fs.write_file("/note", b"stable").unwrap();
        drop(fs);
        // Updating 4097 bytes writes 16 data sectors, one metadata sector, then
        // the superblock. Simulate loss at each request boundary before commit.
        for stop in 0..18 {
            let disk = base.fork();
            let mut fs = CowFs::mount(disk.clone(), RamFs::new()).unwrap();
            fs.device.get_mut().fail_after = Some(stop);
            assert_eq!(fs.write_file("/note", &[42; 4097]), Err(VfsError::Io), "write cut {stop}");
            assert_eq!(fs.read_file("/note").unwrap(), b"stable");
            assert_eq!(fs.create_dir("/later"), Err(VfsError::Io));
            drop(fs);
            let fs = CowFs::mount(disk, RamFs::new()).unwrap();
            assert_eq!(fs.read_file("/note").unwrap(), b"stable", "remount cut {stop}");
        }
    }

    #[test]
    fn old_home_migration_resumes_after_an_interrupted_commit() {
        let base = Disk::new(4);
        let mut fs = CowFs::mount(base.clone(), RamFs::new()).unwrap();
        fs.create_dir("/tiger").unwrap();
        fs.write_file("/tiger/note.txt", b"document").unwrap();
        fs.write_file("/tiger/tiger-desktop.conf", b"clock_24h=false").unwrap();
        drop(fs);
        for header in &mut base.bytes.lock().unwrap()[..2] {
            header[..8].copy_from_slice(LEGACY_MAGIC);
            let checksum = crc32(&header[..52]);
            header[52..56].copy_from_slice(&checksum.to_le_bytes());
        }
        for stop in 0..4 {
            let disk = base.fork();
            let mut fs = CowFs::mount(disk.clone(), RamFs::new()).unwrap();
            fs.device.get_mut().fail_after = Some(stop);
            let _ = crate::identity::migrate_default_home(&mut fs);
            drop(fs);
            let mut fs = CowFs::mount(disk, RamFs::new()).unwrap();
            crate::identity::migrate_default_home(&mut fs).unwrap();
            crate::identity::migrate_default_home(&mut fs).unwrap();
            assert_eq!(fs.read_file("/stoat/note.txt").unwrap(), b"document");
            assert_eq!(fs.read_file("/stoat/stoat-desktop.conf").unwrap(), b"clock_24h=false");
            assert_eq!(fs.metadata("/tiger"), Err(VfsError::NotFound));
        }
    }

    #[test]
    fn home_migration_leaves_conflicting_paths_intact() {
        let mut fs = CowFs::mount(Disk::new(4), RamFs::new()).unwrap();
        fs.create_dir("/tiger").unwrap();
        fs.create_dir("/stoat").unwrap();
        fs.write_file("/tiger/note.txt", b"original").unwrap();
        fs.write_file("/stoat/note.txt", b"destination").unwrap();
        assert_eq!(crate::identity::migrate_default_home(&mut fs), Err(VfsError::AlreadyExists));
        assert_eq!(fs.read_file("/tiger/note.txt").unwrap(), b"original");
        assert_eq!(fs.read_file("/stoat/note.txt").unwrap(), b"destination");
    }

    #[test]
    fn flush_failures_poison_and_never_report_a_successful_save() {
        for cut in 1..=2 {
            let disk = Disk::new(4);
            let mut fs = CowFs::mount(disk.clone(), RamFs::new()).unwrap();
            fs.write_file("/note", b"old").unwrap();
            let flushes = fs.device.get_mut().flushes;
            fs.device.get_mut().fail_flush = Some(flushes + cut);
            assert_eq!(fs.write_file("/note", b"new"), Err(VfsError::Io));
            assert_eq!(fs.read_file("/note").unwrap(), b"old");
            assert_eq!(fs.sync(), Err(VfsError::Io));
            drop(fs);
            let fs = CowFs::mount(disk, RamFs::new()).unwrap();
            let bytes = fs.read_file("/note").unwrap();
            // A failed final flush is ambiguous: the complete commit may already
            // have reached the backing medium. Never promise rollback on disk.
            assert!(bytes == b"old" || bytes == b"new");
        }
    }

    #[test]
    fn corrupt_metadata_falls_back_and_corrupt_file_blocks_return_io() {
        let disk = Disk::new(4);
        let mut fs = CowFs::mount(disk.clone(), RamFs::new()).unwrap();
        fs.write_file("/note", b"old").unwrap();
        fs.write_file("/note", b"new").unwrap();
        let active = fs.active;
        drop(fs);
        disk.bytes.lock().unwrap()[metadata_start(active) as usize][0] ^= 1;
        let fs = CowFs::mount(disk.clone(), RamFs::new()).unwrap();
        assert_eq!(fs.read_file("/note").unwrap(), b"old");
        let block = fs.tree["/note"].blocks[0].block;
        drop(fs);
        disk.bytes.lock().unwrap()[(DATA_START + (block as u64 - 1) * 8) as usize][10] ^= 1;
        let fs = CowFs::mount(disk, RamFs::new()).unwrap();
        assert_eq!(fs.read_file("/note"), Err(VfsError::Io));
    }

    #[test]
    fn full_volume_and_bad_ranges_leave_files_intact_and_writable() {
        let mut fs = CowFs::mount(Disk::new(2), RamFs::new()).unwrap();
        fs.write_file("/note", b"stable").unwrap();
        assert_eq!(fs.write_at("/note", b"x", u64::MAX), Err(VfsError::NoSpace));
        assert_eq!(fs.truncate("/note", u64::MAX), Err(VfsError::NoSpace));
        assert_eq!(fs.write_file("/huge", &vec![1; 2 * 1024 * 1024]), Err(VfsError::NoSpace));
        let full = vec![99; (fs.blocks as usize - 1) * BLOCK_SIZE];
        fs.write_file("/full", &full).unwrap();
        assert_eq!(fs.write_file("/one_more", &[1]), Err(VfsError::NoSpace));
        assert_eq!(fs.read_file("/note").unwrap(), b"stable");
        fs.remove("/full").unwrap();
        // A metadata-only transaction retires the recovery generation, making
        // deleted extents reusable without writing over its data prematurely.
        fs.create_dir("/checkpoint").unwrap();
        fs.write_file("/again", b"reusable").unwrap();
    }

    #[test]
    fn unknown_volumes_and_malformed_metadata_are_never_formatted() {
        let disk = Disk::new(4);
        disk.bytes.lock().unwrap()[0][0] = 17;
        assert!(matches!(CowFs::mount(disk.clone(), RamFs::new()), Err(VfsError::Io)));
        assert_eq!(disk.bytes.lock().unwrap()[0][0], 17);
        let hidden = Disk::new(4);
        hidden.bytes.lock().unwrap()[3456][99] = 77;
        assert!(matches!(CowFs::mount(hidden.clone(), RamFs::new()), Err(VfsError::Io)));
        assert_eq!(hidden.bytes.lock().unwrap()[3456][99], 77);
        assert!(decode_tree(b"TMD2\xff\xff\xff\xff", 100).is_err());
        let mut invalid = Tree::new();
        invalid.insert("/absent/child".to_string(), Node { kind: NodeKind::File, size: 0, blocks: Vec::new() });
        assert!(decode_tree(&encode_tree(&invalid).unwrap(), 100).is_err());
        let mut duplicate = Tree::new();
        for name in ["/a", "/b"] {
            duplicate.insert(name.to_string(), Node { kind: NodeKind::File, size: 1, blocks: vec![BlockRef { block: 1, checksum: 0 }] });
        }
        assert!(decode_tree(&encode_tree(&duplicate).unwrap(), 100).is_err());
    }

    #[test]
    fn v1_volumes_mount_without_reformatting_or_losing_documents() {
        let disk = Disk::new(4);
        let mut fs = SnapshotFs::mount(disk.clone(), RamFs::new()).unwrap();
        fs.create_dir("/Documents").unwrap();
        fs.write_file("/Documents/legacy.txt", b"from StoatOS 0.1").unwrap();
        drop(fs);
        let mut fs = mount(disk, RamFs::new()).unwrap();
        assert_eq!(fs.name(), "stoat-snapshot-v1");
        assert_eq!(fs.read_file("/Documents/legacy.txt").unwrap(), b"from StoatOS 0.1");
        fs.rename("/Documents/legacy.txt", "/Documents/renamed.txt").unwrap();
        assert!(fs.space().unwrap().persistent);
    }

    #[test]
    fn contiguous_blocks_are_batched_and_still_checksummed() {
        let disk = Disk::new(8);
        let mut fs = CowFs::mount(disk.clone(), RamFs::new()).unwrap();
        let bytes: Vec<u8> = (0..6 * BLOCK_SIZE).map(|i| (i.wrapping_mul(37) ^ (i >> 3)) as u8).collect();
        fs.write_file("/run", &bytes).unwrap();
        assert_eq!(fs.device.get_mut().max_write_bytes, 6 * BLOCK_SIZE, "contiguous data blocks were not batched into one transfer");
        fs.device.get_mut().max_read_bytes = 0;
        let mut output = vec![0; bytes.len()];
        fs.read_at("/run", &mut output, 0).unwrap();
        assert_eq!(output, bytes);
        assert_eq!(fs.device.get_mut().max_read_bytes, 6 * BLOCK_SIZE, "contiguous data blocks were not read in one transfer");
        // The batched read path must verify every block, not just the first.
        let middle = fs.tree["/run"].blocks[3].block;
        let sector = (DATA_START + (u64::from(middle) - 1) * 8) as usize;
        disk.bytes.lock().unwrap()[sector][17] ^= 1;
        assert_eq!(fs.read_file("/run"), Err(VfsError::Io));
    }

    #[test]
    fn sector_batch_fallback_bounds_entire_request_before_io() {
        let mut disk = Disk::new(2);
        let mut bytes = [0; BLOCK_SIZE];
        assert_eq!(disk.read_sectors(u64::MAX, &mut bytes), Err(VfsError::Io));
        assert_eq!(disk.write_sectors(disk.sector_count() - 1, &bytes), Err(VfsError::Io));
        assert_eq!(disk.write_sectors(0, &bytes[..513]), Err(VfsError::Io));
        assert_eq!(disk.writes, 0);
        bytes.fill(42);
        disk.write_sectors(5, &bytes).unwrap();
        bytes.fill(0);
        disk.read_sectors(5, &mut bytes).unwrap();
        assert!(bytes.iter().all(|&byte| byte == 42));
    }
}
