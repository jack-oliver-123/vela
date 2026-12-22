use std::process::ExitCode;

fn main() -> ExitCode {
    match vela_core::kernel::run_model_fixture() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}
