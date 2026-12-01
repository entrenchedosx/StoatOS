//! Host-only packaging tool. Calls StoatMC's real generator without replacing it.
//! The resulting terrain snapshot is an initial renderer input, not a saved world.
use horizon_core::position::ChunkPos;
use horizon_core::{noise::PerlinNoise, random::LegacyRandom};
use horizon_world::registry::{BlockRegistry, BlockStateId};
use horizon_world::worldgen::generator::{GeneratorData, OverworldGenerator};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::Instant;

type Error = Box<dyn std::error::Error>;

fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let resources =
        PathBuf::from(args.next().ok_or("usage: stoatmc-export RESOURCES OUTPUT [SEED=1337] [CHUNKS=2] [CHUNK_X=0] [CHUNK_Z=0]")?);
    let output = PathBuf::from(args.next().ok_or("missing output file")?);
    let seed = args.next().map_or(Ok(1337), |a| a.parse::<i64>())?;
    let size = args.next().map_or(Ok(2), |a| a.parse::<i32>())?;
    let chunk_x = args.next().map_or(Ok(0), |a| a.parse::<i32>())?;
    let chunk_z = args.next().map_or(Ok(0), |a| a.parse::<i32>())?;
    if !(1..=16).contains(&size) || args.next().is_some() {
        return Err("CHUNKS must be 1..16 and no extra arguments are accepted".into());
    }
    let origin_x = chunk_x.checked_mul(16).ok_or("chunk x overflow")?;
    let origin_z = chunk_z.checked_mul(16).ok_or("chunk z overflow")?;
    let width = size as usize * 16;
    origin_x.checked_add(width as i32).ok_or("chunk x extent overflow")?;
    origin_z.checked_add(width as i32).ok_or("chunk z extent overflow")?;
    if output.exists() || output.with_extension("json").exists() || output.with_file_name("core-oracle.bin").exists() {
        return Err("refusing to replace an existing exported scene".into());
    }
    let startup = Instant::now();
    let facts = resources.join("facts.json");
    let file = File::open(&facts).map_err(|error| format!("{}: {error}", facts.display()))?;
    let registry = Box::leak(Box::new(BlockRegistry::from_facts_json(file)?));
    let bundle = resources.join("worldgen");
    let data = GeneratorData::load(&bundle, registry).map_err(|error| format!("{}: {error}", bundle.display()))?;
    let generator = OverworldGenerator::new(data.clone(), seed)?;
    let (min_y, height) = generator.level();
    let mut worker = generator.worker();
    let load_ms = startup.elapsed().as_secs_f64() * 1000.0;
    let generation = Instant::now();
    let mut voxels = vec![0u32; width * width * height as usize];
    let mut palette = BTreeSet::new();
    let mut center_surface = min_y;
    for dz in 0..size {
        for dx in 0..size {
            let pos = ChunkPos::new(chunk_x + dx, chunk_z + dz);
            let start = Instant::now();
            let chunk = worker.generate_proto(pos)?;
            for y in min_y..min_y + height {
                for z in 0..16 {
                    for x in 0..16 {
                        let state = chunk.block(pos.x * 16 + x, y, pos.z * 16 + z).0;
                        let ox = (dx * 16 + x) as usize;
                        let oz = (dz * 16 + z) as usize;
                        voxels[((y - min_y) as usize * width + oz) * width + ox] = state;
                        palette.insert(state);
                    }
                }
            }
            if dx == size / 2 && dz == size / 2 {
                let x = pos.x * 16 + 8;
                let z = pos.z * 16 + 8;
                center_surface =
                    (min_y..min_y + height).rev().find(|&y| !data.block_states().get(chunk.block(x, y, z)).air).map_or(min_y, |y| y + 1);
            }
            println!("original StoatMC chunk ({}, {}) generated in {:.3} ms", pos.x, pos.z, start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    let generation_ms = generation.elapsed().as_secs_f64() * 1000.0;
    let state_hash = voxels.iter().fold(0xcbf29ce484222325u64, |hash, &state| (hash ^ u64::from(state)).wrapping_mul(0x100000001b3));
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut out = BufWriter::new(File::create_new(&output)?);
    out.write_all(b"TMCWLD05")?;
    out.write_all(&seed.to_le_bytes())?;
    for value in [origin_x, min_y, origin_z] {
        out.write_all(&value.to_le_bytes())?;
    }
    for value in [width as u32, height as u32, width as u32, palette.len() as u32] {
        out.write_all(&value.to_le_bytes())?;
    }
    let mut descriptors = Vec::new();
    for &id in &palette {
        let state = registry.state(BlockStateId(id)).ok_or("unregistered generated state")?;
        let flags = data.block_states().get(BlockStateId(id));
        let bits = u32::from(flags.air) | (u32::from(flags.fluid) << 1);
        out.write_all(&id.to_le_bytes())?;
        out.write_all(&bits.to_le_bytes())?;
        out.write_all(&(state.name.len() as u32).to_le_bytes())?;
        out.write_all(state.name.as_bytes())?;
        let properties: std::collections::BTreeMap<_, _> =
            state.properties.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect();
        descriptors.push(serde_json::json!({"id":id,"name":state.name,"properties":properties,"air":flags.air,"fluid":flags.fluid}));
    }
    for state in &voxels {
        out.write_all(&state.to_le_bytes())?;
    }
    out.flush()?;
    let metadata = serde_json::json!({
        "format":"TMCWLD05", "source":"horizon-source/crates/horizon-world/src/worldgen/generator.rs",
        "vanilla_reference":horizon_core::VANILLA_VERSION, "data_version":horizon_world::DATA_VERSION,
        "seed":seed,"chunk_origin":[chunk_x,chunk_z],"origin":[origin_x,min_y,origin_z],
        "size":[width,height,width], "layout":"x fastest, z next, y outer; original u32 state IDs; little endian",
        "stages":["BIOMES","TERRAIN including aquifers/surface/carvers"],
        "decoration":false,"simulation_in_exporter":false,"native_generation":false,
        "camera_suggestion":[origin_x + size / 2 * 16 + 8,center_surface + 3,origin_z + size / 2 * 16 + 8],
        "host_resource_load_ms":load_ms,"host_generation_ms":generation_ms,
        "chunks":size*size,"palette":descriptors,"state_hash":format!("{state_hash:016x}"),
        "scope":"Finite original-generator terrain snapshot for a native compatibility renderer. Full game simulation, decoration and original mesher are not executed by this tool."
    });
    let mut json = File::create_new(output.with_extension("json"))?;
    json.write_all(serde_json::to_string_pretty(&metadata)?.as_bytes())?;
    let mut random = LegacyRandom::new(1337);
    let perlin = PerlinNoise::new(&mut random);
    let mut core_hash = 0xcbf29ce484222325u64;
    for i in 0..512i32 {
        let bits = perlin.get3(i as f64 * 0.125, (i % 17) as f64 * 0.25, -(i as f64) * 0.0625).to_bits();
        core_hash = (core_hash ^ bits as u64).wrapping_mul(0x100000001b3);
    }
    let mut oracle = File::create_new(output.with_file_name("core-oracle.bin"))?;
    oracle.write_all(&core_hash.to_le_bytes())?;
    println!("core oracle hash={core_hash:016x}; world state hash={state_hash:016x}");
    println!(
        "exported {} actual StoatMC chunks; {} voxels; {} states; generation {:.3} ms; {} bytes -> {}",
        size * size,
        voxels.len(),
        palette.len(),
        generation_ms,
        fs::metadata(&output)?.len(),
        output.display()
    );
    Ok(())
}
