//! The `aster` binary: serves the app at http://localhost:7070 until
//! Ctrl-C (see `aster::server` for the environment it reads).

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    serve();
}

#[tokio::main]
async fn serve() {
    if let Err(e) = aster::server::run().await {
        aster::log!("{e}");
        std::process::exit(1);
    }
}
