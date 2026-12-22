//! Takes readings from devices and shows the latest: run it with `cargo run -p readings -- help`.

fn main() -> std::process::ExitCode {
    readings::app().run()
}
