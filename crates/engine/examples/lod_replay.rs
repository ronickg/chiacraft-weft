fn main() -> std::io::Result<()> {
    let path = std::env::args_os().nth(1).ok_or_else(|| std::io::Error::other("usage: lod_replay FILE"))?;
    weft_engine::client::lod::replay::run(std::path::Path::new(&path))
}
