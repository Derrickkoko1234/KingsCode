//! Headless `kingscode` CLI binary for running and managing a standalone
//! KingsCode daemon (`serve`, `pair`, `clients`, `service`, `info`, `doctor`).

mod args;
mod clients;
mod doctor;
mod info;
mod pair;
mod runtime_files;
mod serve;
mod service;

use args::{CliAction, parse_args, usage_text};

#[tokio::main]
async fn main() {
    let exit_code = match parse_args(std::env::args().skip(1)) {
        Ok(CliAction::Help(topic)) => {
            println!("{}", usage_text(topic));
            0
        }
        Ok(CliAction::Version) => {
            println!("kingscode {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Ok(CliAction::Serve(serve_args)) => serve::run(serve_args).await,
        Ok(CliAction::Pair(pair_args)) => pair::run(pair_args).await,
        Ok(CliAction::Clients(clients_cmd)) => clients::run(clients_cmd).await,
        Ok(CliAction::Service(service_cmd)) => service::run(service_cmd).await,
        Ok(CliAction::Info(info_args)) => info::run(info_args).await,
        Ok(CliAction::Doctor(doctor_args)) => doctor::run(doctor_args).await,
        Err(err) => {
            eprintln!("Error: {}\n\n{}", err.message, usage_text(err.topic));
            2
        }
    };

    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}
