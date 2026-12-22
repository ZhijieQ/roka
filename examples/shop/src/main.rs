//! A shop anybody can buy from: run it with `cargo run -p shop -- help`.

fn main() -> std::process::ExitCode {
    shop::app().run()
}
