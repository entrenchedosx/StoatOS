//! Initial native Horizon component port. World data comes from the original
//! host generator; resident section storage is the original PalettedContainer.
//! This CPU scene backend is not Horizon's complete wgpu client/game loop.
#![no_std]
extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::{string::String, vec, vec::Vec};
use horizon_core::paletted::{PalettedContainer, Strategy};

#[inline]
fn floor_fast(x: f32) -> f32 {
    let truncated = x as i32 as f32;
    if x < truncated {
        truncated - 1.0
    } else {
        truncated
    }
}

pub const WORLD_MAGIC: &[u8; 8] = b"TMCWLD05";
pub const TEXTURE_MAGIC: &[u8; 8] = b"TMCTEX05";

#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    Truncated,
    Format,
    Bounds,
    State,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], LoadError> {
        let end = self.at.checked_add(count).ok_or(LoadError::Bounds)?;
        let value = self.bytes.get(self.at..end).ok_or(LoadError::Truncated)?;
        self.at = end;
        Ok(value)
    }
    fn u32(&mut self) -> Result<u32, LoadError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, LoadError> {
        Ok(self.u32()? as i32)
    }
}

pub struct Block {
    pub original_id: u32,
    pub flags: u32,
    pub name: String,
    textures: Vec<u32>,
}

pub struct Scene {
    pub seed: i64,
    pub origin: [i32; 3],
    pub size: [usize; 3],
    pub palette: Vec<Block>,
    sections: Vec<PalettedContainer>,
    id_to_palette: Vec<usize>,
    /// Immutable CPU-backend material cache. The original paletted sections
    /// remain authoritative; this is analogous to a renderer's derived mesh.
    render_materials: Vec<u16>,
    /// One bit per voxel: set when the block is a solid (non-air) target.
    solid: Vec<u64>,
    /// Highest solid voxel, used to reject upward rays without traversal.
    max_solid_y: i32,
}

impl Scene {
    pub fn load(world: &[u8], textures: &[u8]) -> Result<Self, LoadError> {
        let mut r = Reader { bytes: world, at: 0 };
        if r.take(8)? != WORLD_MAGIC {
            return Err(LoadError::Format);
        }
        let seed = i64::from_le_bytes(r.take(8)?.try_into().unwrap());
        let origin = [r.i32()?, r.i32()?, r.i32()?];
        let size = [r.u32()? as usize, r.u32()? as usize, r.u32()? as usize];
        if size.iter().any(|&n| n == 0 || n % 16 != 0) || size[0] > 96 || size[1] > 512 || size[2] > 96 {
            return Err(LoadError::Bounds);
        }
        let count = r.u32()? as usize;
        if !(1..=65536).contains(&count) {
            return Err(LoadError::Bounds);
        }
        let mut palette = Vec::with_capacity(count);
        let mut largest = 0;
        for _ in 0..count {
            let original_id = r.u32()?;
            if original_id > 262143 {
                return Err(LoadError::State);
            }
            let flags = r.u32()?;
            let len = r.u32()? as usize;
            if len > 256 || flags & !3 != 0 {
                return Err(LoadError::Format);
            }
            let name = core::str::from_utf8(r.take(len)?).map_err(|_| LoadError::Format)?.into();
            largest = largest.max(original_id as usize);
            palette.push(Block { original_id, flags, name, textures: Vec::new() });
        }
        let mut id_to_palette = vec![usize::MAX; largest + 1];
        for (i, block) in palette.iter().enumerate() {
            let slot = &mut id_to_palette[block.original_id as usize];
            if *slot != usize::MAX {
                return Err(LoadError::State);
            }
            *slot = i;
        }
        let voxels = size[0] * size[1] * size[2];
        let data = r.take(voxels * 4)?;
        if r.at != world.len() {
            return Err(LoadError::Format);
        }
        let mut sections = Vec::with_capacity(voxels / 4096);
        let mut values = vec![0u32; 4096];
        let bits = horizon_core::paletted::ceil_log2(largest + 1).max(1);
        for sy in 0..size[1] / 16 {
            for sz in 0..size[2] / 16 {
                for sx in 0..size[0] / 16 {
                    for y in 0..16 {
                        for z in 0..16 {
                            for x in 0..16 {
                                let index = (((sy * 16 + y) * size[2] + sz * 16 + z) * size[0] + sx * 16 + x) * 4;
                                let id = u32::from_le_bytes(data[index..index + 4].try_into().unwrap());
                                if id_to_palette.get(id as usize).is_none_or(|&p| p == usize::MAX) {
                                    return Err(LoadError::State);
                                }
                                values[y * 256 + z * 16 + x] = id;
                            }
                        }
                    }
                    sections.push(PalettedContainer::from_values(Strategy::blocks(bits), &values));
                }
            }
        }
        let mut t = Reader { bytes: textures, at: 0 };
        if t.take(8)? != TEXTURE_MAGIC || t.u32()? as usize != count {
            return Err(LoadError::Format);
        }
        for _ in 0..count {
            let id = t.u32()? as usize;
            let p = *id_to_palette.get(id).ok_or(LoadError::State)?;
            if p == usize::MAX || !palette[p].textures.is_empty() {
                return Err(LoadError::State);
            }
            let pixels = t.take(3 * 16 * 16 * 4)?;
            palette[p].textures = pixels.as_chunks::<4>().0.iter().map(|p| u32::from_le_bytes(*p)).collect();
        }
        if t.at != textures.len() {
            return Err(LoadError::Format);
        }
        // Derive the traversal acceleration once: a solidity bitmask and an
        // occupancy grid. The authoritative blocks stay in `sections` and the
        // per-voxel material cache stays in `render_materials`.
        let mut render_materials = Vec::with_capacity(voxels);
        let mut solid = vec![0u64; voxels.div_ceil(64)];
        let mut max_solid_y = -1i32;
        let mut index = 0usize;
        for y in 0..size[1] {
            for _z in 0..size[2] {
                for _x in 0..size[0] {
                    let bytes: [u8; 4] = data[index * 4..index * 4 + 4].try_into().map_err(|_| LoadError::Truncated)?;
                    let material = id_to_palette[u32::from_le_bytes(bytes) as usize];
                    render_materials.push(material as u16);
                    if palette[material].flags & 1 == 0 {
                        solid[index >> 6] |= 1 << (index & 63);
                        max_solid_y = max_solid_y.max(y as i32);
                    }
                    index += 1;
                }
            }
        }
        Ok(Self { seed, origin, size, palette, sections, id_to_palette, render_materials, solid, max_solid_y })
    }

    /// Local scene coordinates. Outside the exported area is absent, not new terrain.
    #[inline]
    pub fn state(&self, x: i32, y: i32, z: i32) -> Option<u32> {
        if x < 0 || y < 0 || z < 0 || x as usize >= self.size[0] || y as usize >= self.size[1] || z as usize >= self.size[2] {
            return None;
        }
        let (x, y, z) = (x as usize, y as usize, z as usize);
        let section = ((y / 16) * (self.size[2] / 16) + z / 16) * (self.size[0] / 16) + x / 16;
        Some(self.sections[section].get((y & 15) * 256 + (z & 15) * 16 + (x & 15)))
    }

    #[inline]
    fn block(&self, id: u32) -> &Block {
        &self.palette[self.id_to_palette[id as usize]]
    }

    pub fn surface(&self, x: i32, z: i32) -> f32 {
        for y in (0..self.size[1] as i32).rev() {
            if self.state(x, y, z).is_some_and(|id| self.block(id).flags & 1 == 0) {
                return y as f32 + 1.0;
            }
        }
        0.0
    }

    /// Actual resident section heap, excluding metadata and texture arrays.
    pub fn section_heap_bytes(&self) -> usize {
        self.sections.iter().map(PalettedContainer::heap_bytes).sum()
    }

    pub fn state_hash(&self) -> u64 {
        let mut hash = 0xcbf29ce484222325u64;
        for y in 0..self.size[1] as i32 {
            for z in 0..self.size[2] as i32 {
                for x in 0..self.size[0] as i32 {
                    hash ^= self.state(x, y, z).unwrap() as u64;
                    hash = hash.wrapping_mul(0x100000001b3);
                }
            }
        }
        hash
    }

    /// Frontmost textured voxel hit is the depth test. Actual block models,
    /// lightmaps, fluids and entity render pipelines are not ported by this backend.
    ///
    /// The visible result is the same 160-cell DDA as the original; only wasted
    /// work is removed. Empty 8x8x8 blocks are crossed in one jump, solidity is
    /// a bitmask test instead of a palette indirection, and rays that start
    /// above the highest solid voxel and do not descend are sky by construction.
    pub fn ray(&self, position: [f32; 3], direction: [f32; 3]) -> u32 {
        self.ray_at(position, position.map(libm::floorf).map(|v| v as i32), direction)
    }

    /// Ray entry with the camera cell supplied by the caller. `Camera::render`
    /// computes it once per frame instead of once per pixel.
    #[inline]
    pub fn ray_at(&self, position: [f32; 3], mut cell: [i32; 3], direction: [f32; 3]) -> u32 {
        let sky = |dy: f32| {
            let blue = ((dy + 0.7) * 28.0).clamp(0.0, 45.0) as u32;
            0xff000000 | (125 + blue) << 16 | (170 + blue) << 8 | 235
        };
        let step = direction.map(|d| if d < 0.0 { -1 } else { 1 });
        let delta = direction.map(|d| if d.abs() < 1e-8 { f32::INFINITY } else { (1.0 / d).abs() });
        let mut next = core::array::from_fn::<_, 3, _>(|i| {
            if delta[i].is_infinite() {
                f32::INFINITY
            } else if step[i] > 0 {
                (cell[i] as f32 + 1.0 - position[i]) * delta[i]
            } else {
                (position[i] - cell[i] as f32) * delta[i]
            }
        });
        // A rising ray above the highest solid layer can only touch voxels in
        // that single layer (every later point is strictly higher), so probe the
        // 2D top layer until the ray leaves it instead of tracing empty air.
        if direction[1] > 0.0 && self.max_solid_y >= 0 && position[1] >= self.max_solid_y as f32 {
            let top = self.max_solid_y as usize;
            let exit = (self.max_solid_y as f32 + 1.0 - position[1]) / direction[1];
            let mut cx = cell[0];
            let mut cz = cell[2];
            let mut nx = next[0];
            let mut nz = next[2];
            loop {
                if cx < 0 || cz < 0 || cx as usize >= self.size[0] || cz as usize >= self.size[2] {
                    return sky(direction[1]);
                }
                let index = (top * self.size[2] + cz as usize) * self.size[0] + cx as usize;
                if (self.solid[index >> 6] >> (index & 63)) & 1 != 0 {
                    break;
                }
                let along_x = nx < nz;
                let distance = if along_x { nx } else { nz };
                if distance > exit {
                    return sky(direction[1]);
                }
                if along_x {
                    nx += delta[0];
                    cx += step[0];
                } else {
                    nz += delta[2];
                    cz += step[2];
                }
            }
        }
        let mut distance = 0.0;
        let mut axis = 1;
        let stride = [1usize, self.size[0] * self.size[2], self.size[0]];
        let mut index = (cell[1] as usize * self.size[2] + cell[2] as usize) * self.size[0] + cell[0] as usize;
        for _ in 0..160 {
            // Inspection cameras are constrained inside the exported scene.
            // Once this monotonic ray leaves its finite bounds it cannot
            // re-enter; avoid tracing dozens of nonexistent outside voxels.
            if cell[0] < 0 || cell[1] < 0 || cell[2] < 0 || cell[0] as usize >= self.size[0] || cell[1] as usize >= self.size[1] || cell[2] as usize >= self.size[2] {
                break;
            }
            if (self.solid[index >> 6] >> (index & 63)) & 1 != 0 {
                let block = &self.palette[self.render_materials[index] as usize];
                let hit = core::array::from_fn::<_, 3, _>(|i| position[i] + direction[i] * distance);
                let (u, v, face, shade) = match axis {
                    0 => (hit[2], -hit[1], 1, 0.72),
                    2 => (hit[0], -hit[1], 1, 0.84),
                    _ => (hit[0], hit[2], if step[1] < 0 { 0 } else { 2 }, if step[1] < 0 { 1.0 } else { 0.55 }),
                };
                let tx = ((u - floor_fast(u)) * 16.0) as usize;
                let ty = ((v - floor_fast(v)) * 16.0) as usize;
                let color = block.textures[face * 256 + ty.min(15) * 16 + tx.min(15)];
                // Cutout texels continue the traversal. Water currently uses
                // its first texture frame as an opaque surface, explicitly partial.
                if color >> 24 >= 128 {
                    let fog = (distance / 72.0f32).clamp(0.0, 0.75);
                    let channel = |shift: u32| {
                        let c = ((color >> shift) & 255u32) as f32 * shade;
                        (c * (1.0 - fog) + 174.0 * fog) as u32
                    };
                    return 0xff000000 | channel(16) << 16 | channel(8) << 8 | channel(0);
                }
            }
            axis = if next[0] < next[1] {
                if next[0] < next[2] { 0 } else { 2 }
            } else if next[1] < next[2] {
                1
            } else {
                2
            };
            distance = next[axis];
            if distance > 96.0 || !distance.is_finite() {
                break;
            }
            next[axis] += delta[axis];
            cell[axis] += step[axis];
            index = (index as isize + step[axis] as isize * stride[axis] as isize) as usize;
        }
        sky(direction[1])
    }
}

#[derive(Clone, Copy)]
pub struct Camera {
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}
impl Camera {
    pub fn render(&self, scene: &Scene, pixels: &mut [u32], width: usize, height: usize) {
        assert_eq!(pixels.len(), width * height);
        let (sy, cy) = (libm::sinf(self.yaw), libm::cosf(self.yaw));
        let (sp, cp) = (libm::sinf(self.pitch), libm::cosf(self.pitch));
        let forward = [sy * cp, sp, cy * cp];
        let right = [cy, 0.0, -sy];
        let up = [-sy * sp, cp, -cy * sp];
        let aspect = width as f32 / height as f32;
        let cell = self.position.map(libm::floorf).map(|v| v as i32);
        for y in 0..height {
            let v = (1.0 - (y as f32 + 0.5) * 2.0 / height as f32) * 0.70;
            for x in 0..width {
                let u = ((x as f32 + 0.5) * 2.0 / width as f32 - 1.0) * 0.70 * aspect;
                let direction = core::array::from_fn(|i| forward[i] + right[i] * u + up[i] * v);
                pixels[y * width + x] = scene.ray_at(self.position, cell, direction);
            }
        }
    }

    pub fn encode(self, scene_hash: u64) -> Vec<u8> {
        let mut bytes = b"TMCVIEW5".to_vec();
        bytes.extend_from_slice(&scene_hash.to_le_bytes());
        for f in self.position.into_iter().chain([self.yaw, self.pitch]) {
            bytes.extend_from_slice(&f.to_le_bytes());
        }
        bytes
    }

    pub fn decode(bytes: &[u8], scene: &Scene, hash: u64) -> Result<Self, LoadError> {
        if bytes.len() != 36 || &bytes[..8] != b"TMCVIEW5" || bytes[8..16] != hash.to_le_bytes() {
            return Err(LoadError::Format);
        }
        let values: [f32; 5] = core::array::from_fn(|i| f32::from_le_bytes(bytes[16 + i * 4..20 + i * 4].try_into().unwrap()));
        if values.iter().any(|v| !v.is_finite())
            || values[..3].iter().zip(scene.size).any(|(&v, n)| v < 0.0 || v >= n as f32)
            || values[4].abs() > 1.5
            || values[3].abs() > 1000.0
        {
            return Err(LoadError::Bounds);
        }
        Ok(Self { position: [values[0], values[1], values[2]], yaw: values[3], pitch: values[4] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Vec<u8>, Vec<u8>) {
        let mut bytes = WORLD_MAGIC.to_vec();
        bytes.extend_from_slice(&1337i64.to_le_bytes());
        for value in [0i32, -64, 0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in [16u32, 16, 16, 2] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for (id, flags, name) in [(0u32, 1u32, "minecraft:air"), (1, 0, "minecraft:stone")] {
            for value in [id, flags, name.len() as u32] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.extend_from_slice(name.as_bytes());
        }
        for y in 0..16 {
            for _ in 0..256 {
                bytes.extend_from_slice(&(if y == 4 { 1u32 } else { 0 }).to_le_bytes());
            }
        }
        let mut tex = TEXTURE_MAGIC.to_vec();
        tex.extend_from_slice(&2u32.to_le_bytes());
        for id in [0u32, 1] {
            tex.extend_from_slice(&id.to_le_bytes());
            for _ in 0..768 {
                tex.extend_from_slice(&0xffd08040u32.to_le_bytes());
            }
        }
        (bytes, tex)
    }

    #[test]
    fn original_paletted_storage_and_frontmost_textured_hit() {
        let (world, textures) = fixture();
        let scene = Scene::load(&world, &textures).unwrap();
        assert_eq!(scene.state(3, 4, 7), Some(1));
        assert_eq!(scene.state(3, 3, 7), Some(0));
        assert_eq!(scene.state(16, 4, 7), None);
        assert_eq!(scene.surface(3, 7), 5.0);
        let hit = scene.ray([3.5, 5.5, 7.5], [0.0, -1.0, 0.0]);
        assert_eq!(hit >> 24, 255);
        assert!(hit & 0xff0000 > 0xa00000, "top face must hit the orange stone texture");
        assert_ne!(hit, scene.ray([3.5, 5.5, 7.5], [0.0, 1.0, 0.0]));
    }

    #[test]
    fn malformed_assets_fail_without_out_of_bounds_access() {
        let (world, textures) = fixture();
        for n in [0, 7, 20, 43, world.len() - 1] {
            assert!(Scene::load(&world[..n], &textures).is_err());
        }
        assert!(Scene::load(&world, &textures[..textures.len() - 1]).is_err());
        let mut invalid = world.clone();
        invalid[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Scene::load(&invalid, &textures).is_err());
        let mut invalid = world;
        let len = invalid.len();
        invalid[len - 4..].copy_from_slice(&999u32.to_le_bytes());
        assert!(Scene::load(&invalid, &textures).is_err());
    }

    #[test]
    fn saved_camera_rejects_wrong_world_nan_and_outside_coordinates() {
        let (world, textures) = fixture();
        let scene = Scene::load(&world, &textures).unwrap();
        let camera = Camera { position: [3.0, 7.0, 8.0], yaw: 0.4, pitch: -0.3 };
        let hash = scene.state_hash();
        assert_eq!(Camera::decode(&camera.encode(hash), &scene, hash).unwrap().position, camera.position);
        assert!(Camera::decode(&camera.encode(hash), &scene, hash ^ 1).is_err());
        let bad = Camera { position: [f32::NAN, 7.0, 8.0], ..camera };
        assert!(Camera::decode(&bad.encode(hash), &scene, hash).is_err());
        let bad = Camera { position: [-0.1, 7.0, 8.0], ..camera };
        assert!(Camera::decode(&bad.encode(hash), &scene, hash).is_err());
    }

    fn encoded_fixture(size: [u32; 3], palette: &[(u32, u32, u32)], state: impl Fn(u32, u32, u32) -> u32) -> (Vec<u8>, Vec<u8>) {
        let mut world = WORLD_MAGIC.to_vec();
        world.extend_from_slice(&7i64.to_le_bytes());
        for origin in [-32i32, -64, 48] {
            world.extend_from_slice(&origin.to_le_bytes());
        }
        for length in size {
            world.extend_from_slice(&length.to_le_bytes());
        }
        world.extend_from_slice(&(palette.len() as u32).to_le_bytes());
        let mut textures = TEXTURE_MAGIC.to_vec();
        textures.extend_from_slice(&(palette.len() as u32).to_le_bytes());
        for &(id, flags, color) in palette {
            let name = alloc::format!("test:block_{id}");
            for value in [id, flags, name.len() as u32] {
                world.extend_from_slice(&value.to_le_bytes());
            }
            world.extend_from_slice(name.as_bytes());
            textures.extend_from_slice(&id.to_le_bytes());
            for _ in 0..768 {
                textures.extend_from_slice(&color.to_le_bytes());
            }
        }
        for y in 0..size[1] {
            for z in 0..size[2] {
                for x in 0..size[0] {
                    world.extend_from_slice(&state(x, y, z).to_le_bytes());
                }
            }
        }
        (world, textures)
    }

    #[test]
    fn sparse_original_ids_survive_global_palettes_and_all_section_boundaries() {
        // More than 256 distinct states per section exercises the original
        // container's global palette. Sparse IDs exercise registry IDs rather
        // than accidentally using export-palette indices as block states.
        let palette: Vec<_> = (0..300u32).map(|i| (i * 701 + 7, 0, 0xffaabbcc)).collect();
        let state = |x, y, z| palette[((y * 32 + z) * 32 + x) as usize % palette.len()].0;
        let (world, textures) = encoded_fixture([32, 32, 32], &palette, state);
        let scene = Scene::load(&world, &textures).unwrap();
        for y in 0..32 {
            for z in 0..32 {
                for x in 0..32 {
                    assert_eq!(scene.state(x, y, z), Some(state(x as u32, y as u32, z as u32)), "voxel {x},{y},{z}");
                }
            }
        }
        for outside in [[-1, 0, 0], [0, -1, 0], [0, 0, -1], [32, 0, 0], [0, 32, 0], [0, 0, 32]] {
            assert_eq!(scene.state(outside[0], outside[1], outside[2]), None);
        }
    }

    #[test]
    fn duplicate_or_unmapped_palette_and_texture_ids_are_rejected() {
        let (world, textures) = fixture();
        let mut duplicate_state = world.clone();
        let first_name_len = u32::from_le_bytes(world[52..56].try_into().unwrap()) as usize;
        let second_id = 44 + 12 + first_name_len;
        duplicate_state[second_id..second_id + 4].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(Scene::load(&duplicate_state, &textures), Err(LoadError::State)));

        let second_texture_id = 12 + 4 + 768 * 4;
        for invalid_id in [0u32, 999] {
            let mut invalid_textures = textures.clone();
            invalid_textures[second_texture_id..second_texture_id + 4].copy_from_slice(&invalid_id.to_le_bytes());
            assert!(matches!(Scene::load(&world, &invalid_textures), Err(LoadError::State)));
        }
        let mut trailing_world = world.clone();
        trailing_world.push(0);
        assert!(matches!(Scene::load(&trailing_world, &textures), Err(LoadError::Format)));
        let mut trailing_textures = textures;
        trailing_textures.push(0);
        assert!(matches!(Scene::load(&world, &trailing_textures), Err(LoadError::Format)));
    }

    #[test]
    fn cutout_texel_continues_to_opaque_voxel_behind_it() {
        let state = |_, y, _| match y {
            4 => 1,
            3 => 2,
            _ => 0,
        };
        for (alpha, blue_expected) in [(0u32, true), (127, true), (128, false), (255, false)] {
            let palette = [(0, 1, 0), (1, 0, alpha << 24 | 0xff0000), (2, 0, 0xff0000ff)];
            let (world, textures) = encoded_fixture([16, 16, 16], &palette, state);
            let scene = Scene::load(&world, &textures).unwrap();
            let color = scene.ray([3.5, 6.5, 7.5], [0.0, -1.0, 0.0]);
            let red = (color >> 16) & 255;
            let blue = color & 255;
            if blue_expected {
                assert!(blue > 200 && red < 20, "alpha {alpha}: expected blue voxel behind cutout; {color:08x}");
            } else {
                assert!(red > 200 && blue < 20, "alpha {alpha}: expected opaque red front voxel; {color:08x}");
            }
        }
    }

    /// Traversal statistics for the four benchmark cameras: how many rays hit,
    /// exit the scene, or are rejected as sky, and how many cells each walks.
    #[test]
    #[ignore = "requires packaged assets; run explicitly"]
    fn render_statistics() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/stoatmc-assets");
        let world = std::fs::read(root.join("world.bin")).expect("world.bin");
        let textures = std::fs::read(root.join("textures.bin")).expect("textures.bin");
        let scene = Scene::load(&world, &textures).expect("valid assets");
        let (width, height) = (240usize, 135usize);
        let x = (scene.size[0] / 2) as f32;
        let z = (scene.size[2] / 3) as f32;
        let y = (scene.surface(x as i32, z as i32) + 3.0).min(scene.size[1] as f32 - 1.0);
        let cameras = [
            Camera { position: [x, y, z], yaw: 0.30, pitch: -0.30 },
            Camera { position: [x, y, z], yaw: 1.80, pitch: -0.10 },
            Camera { position: [x, y, z], yaw: 3.30, pitch: 0.20 },
            Camera { position: [x, y, z], yaw: 4.80, pitch: -0.55 },
        ];
        let mut hist = [0usize; 161];
        let mut hits = 0usize;
        let mut sky = 0usize;
        let mut escaped = 0usize;
        let mut total_steps = 0usize;
        for camera in cameras {
            let (sy, cy) = (libm::sinf(camera.yaw), libm::cosf(camera.yaw));
            let (sp, cp) = (libm::sinf(camera.pitch), libm::cosf(camera.pitch));
            let forward = [sy * cp, sp, cy * cp];
            let right = [cy, 0.0, -sy];
            let up = [-sy * sp, cp, -cy * sp];
            let aspect = width as f32 / height as f32;
            for py in 0..height {
                let v = (1.0 - (py as f32 + 0.5) * 2.0 / height as f32) * 0.70;
                for px in 0..width {
                    let u = ((px as f32 + 0.5) * 2.0 / width as f32 - 1.0) * 0.70 * aspect;
                    let d = core::array::from_fn::<_, 3, _>(|i| forward[i] + right[i] * u + up[i] * v);
                    let mut cell = camera.position.map(libm::floorf).map(|v| v as i32);
                    let step = d.map(|v| if v < 0.0 { -1 } else { 1 });
                    let delta = d.map(|v| if v.abs() < 1e-8 { f32::INFINITY } else { (1.0 / v).abs() });
                    let mut next = core::array::from_fn::<_, 3, _>(|i| {
                        if delta[i].is_infinite() {
                            f32::INFINITY
                        } else if step[i] > 0 {
                            (cell[i] as f32 + 1.0 - camera.position[i]) * delta[i]
                        } else {
                            (camera.position[i] - cell[i] as f32) * delta[i]
                        }
                    });
                    if d[1] > 0.0 && scene.max_solid_y >= 0 && camera.position[1] >= scene.max_solid_y as f32 {
                        let top = scene.max_solid_y as usize;
                        let exit = (scene.max_solid_y as f32 + 1.0 - camera.position[1]) / d[1];
                        let mut cx = cell[0];
                        let mut cz = cell[2];
                        let mut nx = next[0];
                        let mut nz = next[2];
                        let mut is_sky = false;
                        loop {
                            if cx < 0 || cz < 0 || cx as usize >= scene.size[0] || cz as usize >= scene.size[2] {
                                is_sky = true;
                                break;
                            }
                            let index = (top * scene.size[2] + cz as usize) * scene.size[0] + cx as usize;
                            if (scene.solid[index >> 6] >> (index & 63)) & 1 != 0 {
                                break;
                            }
                            let along_x = nx < nz;
                            let distance = if along_x { nx } else { nz };
                            if distance > exit {
                                is_sky = true;
                                break;
                            }
                            if along_x {
                                nx += delta[0];
                                cx += step[0];
                            } else {
                                nz += delta[2];
                                cz += step[2];
                            }
                        }
                        if is_sky {
                            sky += 1;
                            continue;
                        }
                    }
                    let mut steps = 0usize;
                    let mut hit = false;
                    loop {
                        if cell.iter().zip(scene.size).any(|(&c, n)| c < 0 || c as usize >= n) {
                            break;
                        }
                        let index = (cell[1] as usize * scene.size[2] + cell[2] as usize) * scene.size[0] + cell[0] as usize;
                        if (scene.solid[index >> 6] >> (index & 63)) & 1 != 0 {
                            hit = true;
                            break;
                        }
                        let axis = if next[0] < next[1] {
                            if next[0] < next[2] { 0 } else { 2 }
                        } else if next[1] < next[2] {
                            1
                        } else {
                            2
                        };
                        if next[axis] > 96.0 || !next[axis].is_finite() || steps == 159 {
                            break;
                        }
                        next[axis] += delta[axis];
                        cell[axis] += step[axis];
                        steps += 1;
                    }
                    total_steps += steps;
                    hist[steps.min(160)] += 1;
                    if hit {
                        hits += 1;
                    } else {
                        escaped += 1;
                    }
                }
            }
        }
        let rays = hits + sky + escaped;
        let mut cumulative = 0usize;
        let mut median = 0usize;
        let mut p95 = 0usize;
        for (steps, count) in hist.iter().enumerate() {
            cumulative += count;
            if median == 0 && cumulative * 2 >= rays {
                median = steps;
            }
            if p95 == 0 && cumulative * 100 >= rays * 95 {
                p95 = steps;
            }
        }
        std::println!(
            "STATS rays={rays} sky_early={sky} hits={hits} escaped={escaped} avg_steps={:.1} median_steps={median} p95_steps={p95} max_solid_y={} solid_bytes={}",
            total_steps as f64 / rays as f64,
            scene.max_solid_y,
            scene.size[0] * scene.size[1] * scene.size[2] / 8
        );
    }

    /// Pre-optimisation traversal, kept only for the pixel-equivalence test.
    fn baseline_ray(scene: &Scene, position: [f32; 3], direction: [f32; 3]) -> u32 {
        let mut cell = position.map(libm::floorf).map(|v| v as i32);
        let step = direction.map(|d| if d < 0.0 { -1 } else { 1 });
        let delta = direction.map(|d| if d.abs() < 1e-8 { f32::INFINITY } else { (1.0 / d).abs() });
        let mut next = core::array::from_fn::<_, 3, _>(|i| {
            if delta[i].is_infinite() {
                f32::INFINITY
            } else if step[i] > 0 {
                (cell[i] as f32 + 1.0 - position[i]) * delta[i]
            } else {
                (position[i] - cell[i] as f32) * delta[i]
            }
        });
        let mut distance = 0.0;
        let mut axis = 1;
        for _ in 0..160 {
            if cell.iter().zip(scene.size).any(|(&c, n)| c < 0 || c as usize >= n) {
                break;
            }
            let index = (cell[1] as usize * scene.size[2] + cell[2] as usize) * scene.size[0] + cell[0] as usize;
            let block = &scene.palette[scene.render_materials[index] as usize];
            if block.flags & 1 == 0 {
                let hit = core::array::from_fn::<_, 3, _>(|i| position[i] + direction[i] * distance);
                let (u, v, face, shade) = match axis {
                    0 => (hit[2], -hit[1], 1, 0.72),
                    2 => (hit[0], -hit[1], 1, 0.84),
                    _ => (hit[0], hit[2], if step[1] < 0 { 0 } else { 2 }, if step[1] < 0 { 1.0 } else { 0.55 }),
                };
                let tx = ((u - libm::floorf(u)) * 16.0) as usize;
                let ty = ((v - libm::floorf(v)) * 16.0) as usize;
                let color = block.textures[face * 256 + ty.min(15) * 16 + tx.min(15)];
                if color >> 24 >= 128 {
                    let fog = (distance / 72.0f32).clamp(0.0, 0.75);
                    let channel = |shift: u32| {
                        let c = ((color >> shift) & 255u32) as f32 * shade;
                        (c * (1.0 - fog) + 174.0 * fog) as u32
                    };
                    return 0xff000000 | channel(16) << 16 | channel(8) << 8 | channel(0);
                }
            }
            axis = if next[0] < next[1] {
                if next[0] < next[2] { 0 } else { 2 }
            } else if next[1] < next[2] {
                1
            } else {
                2
            };
            distance = next[axis];
            if distance > 96.0 || !distance.is_finite() {
                break;
            }
            next[axis] += delta[axis];
            cell[axis] += step[axis];
        }
        let blue = ((direction[1] + 0.7) * 28.0).clamp(0.0, 45.0) as u32;
        0xff000000 | (125 + blue) << 16 | (170 + blue) << 8 | 235
    }

    /// The optimisation must not change the picture. This compares every pixel
    /// of the real packaged scene against the previous traversal.
    #[test]
    #[ignore = "requires packaged assets; run explicitly"]
    fn optimised_traversal_is_pixel_identical() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/stoatmc-assets");
        let world = std::fs::read(root.join("world.bin")).expect("world.bin; run `cargo xtask stoatmc` first");
        let textures = std::fs::read(root.join("textures.bin")).expect("textures.bin");
        let scene = Scene::load(&world, &textures).expect("valid assets");
        let (width, height) = (240usize, 135usize);
        let x = (scene.size[0] / 2) as f32;
        let z = (scene.size[2] / 3) as f32;
        let y = (scene.surface(x as i32, z as i32) + 3.0).min(scene.size[1] as f32 - 1.0);
        let cameras = [
            Camera { position: [x, y, z], yaw: 0.30, pitch: -0.30 },
            Camera { position: [x, y, z], yaw: 1.80, pitch: -0.10 },
            Camera { position: [x, y, z], yaw: 3.30, pitch: 0.20 },
            Camera { position: [x, y, z], yaw: 4.80, pitch: -0.55 },
        ];
        let mut diff = 0usize;
        let mut total = 0usize;
        let mut largest = 0u32;
        let mut before_us = 0u128;
        let mut after_us = 0u128;
        for camera in cameras {
            let (sy, cy) = (libm::sinf(camera.yaw), libm::cosf(camera.yaw));
            let (sp, cp) = (libm::sinf(camera.pitch), libm::cosf(camera.pitch));
            let forward = [sy * cp, sp, cy * cp];
            let right = [cy, 0.0, -sy];
            let up = [-sy * sp, cp, -cy * sp];
            let aspect = width as f32 / height as f32;
            for py in 0..height {
                let v = (1.0 - (py as f32 + 0.5) * 2.0 / height as f32) * 0.70;
                for px in 0..width {
                    let u = ((px as f32 + 0.5) * 2.0 / width as f32 - 1.0) * 0.70 * aspect;
                    let direction = core::array::from_fn(|i| forward[i] + right[i] * u + up[i] * v);
                    let clock = std::time::Instant::now();
                    let before = baseline_ray(&scene, camera.position, direction);
                    before_us += clock.elapsed().as_nanos();
                    let clock = std::time::Instant::now();
                    let after = scene.ray(camera.position, direction);
                    after_us += clock.elapsed().as_nanos();
                    if before != after {
                        diff += 1;
                        let delta = before.abs_diff(after);
                        largest = largest.max(delta);
                    }
                    total += 1;
                }
            }
        }
        std::println!(
            "EQUIV pixels={total} differing={diff} largest_delta={largest} baseline_ms={} optimised_ms={}",
            before_us / 1_000_000,
            after_us / 1_000_000
        );
        if diff != 0 {
            let camera = cameras[0];
            let (sy, cy) = (libm::sinf(camera.yaw), libm::cosf(camera.yaw));
            let (sp, cp) = (libm::sinf(camera.pitch), libm::cosf(camera.pitch));
            let forward = [sy * cp, sp, cy * cp];
            let right = [cy, 0.0, -sy];
            let up = [-sy * sp, cp, -cy * sp];
            let aspect = width as f32 / height as f32;
            let mut shown = 0;
            for py in 0..height {
                let v = (1.0 - (py as f32 + 0.5) * 2.0 / height as f32) * 0.70;
                for px in 0..width {
                    let u = ((px as f32 + 0.5) * 2.0 / width as f32 - 1.0) * 0.70 * aspect;
                    let direction = core::array::from_fn(|i| forward[i] + right[i] * u + up[i] * v);
                    let before = baseline_ray(&scene, camera.position, direction);
                    let after = scene.ray(camera.position, direction);
                    if before != after && shown < 12 {
                        shown += 1;
                        std::println!(
                            "DIFF px={px} py={py} dir=({:.4},{:.4},{:.4}) before={before:08x} after={after:08x}",
                            direction[0], direction[1], direction[2]
                        );
                    }
                }
            }
        }
        assert_eq!(diff, 0, "optimised traversal changed {diff} of {total} pixels (largest delta {largest})");
    }

    /// Host-side measurement of the exact renderer the native viewer runs.
    /// The packaged assets are required; run explicitly with `--ignored`.
    #[test]
    #[ignore = "host renderer benchmark; run explicitly"]
    fn render_benchmark() {
        use std::time::Instant;

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/stoatmc-assets");
        let world = std::fs::read(root.join("world.bin")).expect("world.bin; run `cargo xtask stoatmc` first");
        let textures = std::fs::read(root.join("textures.bin")).expect("textures.bin");
        let scene = Scene::load(&world, &textures).expect("valid assets");
        let (width, height) = (240usize, 135usize);
        let x = (scene.size[0] / 2) as f32;
        let z = (scene.size[2] / 3) as f32;
        let y = (scene.surface(x as i32, z as i32) + 3.0).min(scene.size[1] as f32 - 1.0);
        let cameras = [
            Camera { position: [x, y, z], yaw: 0.30, pitch: -0.30 },
            Camera { position: [x, y, z], yaw: 1.80, pitch: -0.10 },
            Camera { position: [x, y, z], yaw: 3.30, pitch: 0.20 },
            Camera { position: [x, y, z], yaw: 4.80, pitch: -0.55 },
        ];
        let mut pixels = vec![0u32; width * height];
        for camera in &cameras {
            camera.render(&scene, &mut pixels, width, height);
        }
        let mut times = Vec::new();
        let mut hashes = Vec::new();
        for (index, camera) in cameras.iter().enumerate() {
            for _ in 0..24 {
                let start = Instant::now();
                camera.render(&scene, &mut pixels, width, height);
                times.push(start.elapsed().as_nanos() as u64);
            }
            let mut hash = 0xcbf29ce484222325u64;
            for &pixel in &pixels {
                hash = (hash ^ pixel as u64).wrapping_mul(0x100000001b3);
            }
            hashes.push(hash);
            if let Some(path) = std::env::var_os("STOATMC_DUMP") {
                std::fs::create_dir_all(&path).expect("dump directory");
                let mut ppm = alloc::format!("P6\n{width} {height}\n255\n").into_bytes();
                for pixel in &pixels {
                    ppm.extend_from_slice(&[(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8]);
                }
                std::fs::write(std::path::Path::new(&path).join(alloc::format!("camera-{index}.ppm")), ppm)
                    .expect("write dump");
            }
        }
        times.sort_unstable();
        let at = |percent: usize| times[(times.len() - 1) * percent / 100];
        let mean = times.iter().sum::<u64>() / times.len() as u64;
        let hashes: Vec<alloc::string::String> = hashes.iter().map(|hash| alloc::format!("{hash:016x}")).collect();
        std::println!(
            "PERF frames={} mean_us={mean} median_us={} p95_us={} p99_us={} hashes={}",
            times.len(),
            at(50),
            at(95),
            at(99),
            hashes.join(",")
        );
    }
}
