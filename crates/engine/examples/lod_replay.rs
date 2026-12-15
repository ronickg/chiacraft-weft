//! chiacraft (lod-replay, 12-11, from PR #6): replays a `WEFT_LOD_RECORD` file's cover decisions on the CPU
//! (`client::lod::replay`, `notes/crew/lod-replay.md`). Usage: `cargo run -p weft_engine --example lod_replay -- FILE`.
fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or_else(|| std::io::Error::other("usage: lod_replay FILE"))?;
    weft_engine::client::lod::replay::run(std::path::Path::new(&path))
}
