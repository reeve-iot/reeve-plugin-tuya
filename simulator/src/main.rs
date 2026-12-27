use std::io::BufRead;
use std::process::ExitCode;

use serde_json::Value;
use tuya_simulator::{Habit, Model, Options, Simulator};

const USAGE: &str = "\
Plays one Tuya device on the local network until its input ends.

usage: tuya-simulator --model <model> [--version <version>] [--id <id>] [--key <key>] [--port <port>] [--quiet]

  --model    switch, strip, plug, old-plug, bulb, white-bulb, old-bulb, dimmer or heater
  --version  version of the protocol: 3.1, 3.3 (default), 3.4 or 3.5
  --id       device id, bf00000000000simulator by default
  --key      local key of 16 characters, 0123456789abcdef by default
  --port     TCP port, 6668 by default
  --quiet    do not announce the device, as if the network did not carry broadcasts

A line `number=value` on standard input changes a data point of the device and reports it, for example 1=true.";

fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let simulator = match Simulator::start(options) {
        Ok(simulator) => simulator,
        Err(error) => {
            eprintln!("The device cannot start: {error}");
            return ExitCode::FAILURE;
        }
    };
    println!("{}\n{}", simulator.address(), simulator.state());
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        if let Some((number, value)) = line.split_once('=')
            && let Ok(number) = number.trim().parse()
        {
            simulator.set(number, serde_json::from_str(value).unwrap_or_else(|_| Value::from(value)));
        }
        println!("{}", simulator.state());
    }
    ExitCode::SUCCESS
}

fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut model = None;
    let mut options = Options {
        model: Model::Switch,
        id: "bf00000000000simulator".into(),
        key: "0123456789abcdef".into(),
        version: "3.3".into(),
        port: 6668,
        broadcasts: true,
        habit: Habit::Usual,
    };
    while let Some(argument) = arguments.next() {
        if argument == "--quiet" {
            options.broadcasts = false;
            continue;
        }
        let value = arguments.next().ok_or_else(|| format!("{argument} needs a value."))?;
        match argument.as_str() {
            "--model" => model = Model::ALL.iter().find(|(name, _)| *name == value).map(|(_, model)| *model),
            "--version" if ["3.1", "3.3", "3.4", "3.5"].contains(&value.as_str()) => options.version = value,
            "--id" => options.id = value,
            "--key" if value.len() == 16 => options.key = value,
            "--port" => options.port = value.parse().map_err(|_| format!("'{value}' is not a port."))?,
            _ => return Err(format!("{argument} cannot be '{value}'.")),
        }
    }
    options.model = model.ok_or("Name a device with --model.")?;
    Ok(options)
}
