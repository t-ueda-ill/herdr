//! The `herdr` executable. The program lives in the library, which other
//! clients such as the desktop window also build on.

fn main() -> std::io::Result<()> {
    herdr::run()
}
