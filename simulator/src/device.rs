use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::wire::{Call, FRESHEN, GET, GET_V2, NEGOTIATE, NEGOTIATE_DONE, PING, SET, SET_V2, Wire};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    Switch,
    Strip,
    Plug,
    OldPlug,
    Bulb,
    WhiteBulb,
    OldBulb,
    Dimmer,
    Heater,
}

impl Model {
    pub const ALL: [(&'static str, Model); 9] = [
        ("switch", Model::Switch),
        ("strip", Model::Strip),
        ("plug", Model::Plug),
        ("old-plug", Model::OldPlug),
        ("bulb", Model::Bulb),
        ("white-bulb", Model::WhiteBulb),
        ("old-bulb", Model::OldBulb),
        ("dimmer", Model::Dimmer),
        ("heater", Model::Heater),
    ];

    fn points(self) -> Value {
        match self {
            Model::Switch => json!({"1": false, "9": 0, "38": "0", "44": "", "47": "flip"}),
            Model::Strip => json!({"1": false, "2": false, "3": false, "7": false, "9": 0, "10": 0, "11": 0, "15": 0}),
            Model::Plug => {
                json!({"1": false, "9": 0, "17": 1, "18": 304, "19": 542, "20": 2240, "21": 1, "26": 0, "38": "memory", "41": false})
            }
            Model::OldPlug => json!({"1": true, "2": 0, "4": 862, "5": 1988, "6": 2393}),
            Model::Bulb => json!({
                "20": false, "21": "white", "22": 505, "23": 500, "24": "007803e803e8", "25": "000e0d0000000000000000c80000", "26": 0
            }),
            Model::WhiteBulb => json!({"20": false, "22": 1000, "26": 0}),
            Model::OldBulb => json!({"1": false, "2": "white", "3": 255, "4": 0, "5": "ff00000000ffff", "6": ""}),
            Model::Dimmer => json!({"1": false, "2": 505, "3": 10, "4": "LED"}),
            Model::Heater => json!({"1": true, "2": 21, "3": 19, "4": "low"}),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Habit {
    Usual,
    WantsNumbers,
    ReportsWithoutAnswering,
    RefusesCommands,
    IgnoresCommands,
    AcknowledgesOnly,
    LimitsBrightness,
    AcknowledgesLate,
    AnswersWithSequenceZero,
    HidesItsState,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub model: Model,
    pub id: String,
    pub key: String,
    pub version: String,
    pub port: u16,
    pub broadcasts: bool,
    pub habit: Habit,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Received {
    pub points: BTreeMap<u8, Value>,
}

pub struct Device {
    options: Options,
    points: BTreeMap<u8, Value>,
    received: Vec<Received>,
    late: Vec<Vec<u8>>,
}

impl Device {
    pub fn new(options: Options) -> Device {
        let points = options.model.points();
        let points = points.as_object().unwrap().iter().map(|(number, value)| (number.parse().unwrap(), value.clone())).collect();
        Device { options, points, received: Vec::new(), late: Vec::new() }
    }

    pub fn wire(&self) -> Wire {
        let generation = self.options.version.replace('.', "").parse().unwrap_or(33);
        Wire::new(generation, self.options.key.as_bytes().try_into().expect("a local key has 16 characters"))
    }

    pub fn pair(&mut self, key: &str) {
        self.options.key = key.into();
    }

    pub fn point(&self, number: u8) -> Value {
        self.points.get(&number).cloned().unwrap_or(Value::Null)
    }

    pub fn state(&self) -> Value {
        self.points.iter().map(|(number, value)| (number.to_string(), value.clone())).collect::<serde_json::Map<_, _>>().into()
    }

    pub fn set(&mut self, number: u8, value: Value) {
        self.points.insert(number, value);
    }

    pub fn note(&mut self, call: &Call) {
        self.received.push(Received { points: call.points() });
    }

    pub fn received(&self) -> Vec<Received> {
        self.received.clone()
    }

    pub fn answer(&mut self, call: &Call, wire: &mut Wire) -> Vec<Vec<u8>> {
        let habit = self.options.habit;
        match call.kind {
            NEGOTIATE => wire.negotiate(call).into_iter().collect(),
            NEGOTIATE_DONE => {
                wire.settle(call);
                Vec::new()
            }
            PING => vec![wire.answer(call, 0, b"")],
            GET | GET_V2 if habit == Habit::HidesItsState => vec![wire.answer(call, 0, b"")],
            GET | GET_V2 if habit == Habit::WantsNumbers => vec![wire.answer(call, 1, b"json obj data unvalid")],
            GET | GET_V2 => vec![wire.answer(call, 0, json!({"dps": self.state()}).to_string().as_bytes())],
            SET | SET_V2 if call.is_a_command() => self.obey(call, wire, habit),
            SET | SET_V2 => {
                let asked = call.points();
                let known: serde_json::Map<_, _> = self
                    .points
                    .iter()
                    .filter(|(number, _)| asked.contains_key(number))
                    .map(|(n, v)| (n.to_string(), v.clone()))
                    .collect();
                vec![wire.answer(call, 0, json!({"dps": known}).to_string().as_bytes())]
            }
            FRESHEN => {
                let mut replies = vec![wire.answer(call, 0, b"")];
                for number in call.json()["dpId"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
                    if let Some(value) = self.points.get(&(number as u8)) {
                        replies.push(wire.push(number as u8, value.clone()));
                    }
                }
                replies
            }
            _ => vec![wire.answer(call, 1, b"unknown command")],
        }
    }

    fn obey(&mut self, call: &Call, wire: &mut Wire, habit: Habit) -> Vec<Vec<u8>> {
        match habit {
            Habit::RefusesCommands => return vec![wire.answer(call, 1, b"")],
            Habit::IgnoresCommands => return Vec::new(),
            Habit::AnswersWithSequenceZero => {
                self.points.extend(call.points());
                return vec![wire.answer(&Call { number: 0, kind: call.kind, payload: Vec::new() }, 0, b"")];
            }
            Habit::AcknowledgesOnly => return vec![wire.answer(call, 0, b"")],
            Habit::AcknowledgesLate if !self.late.is_empty() => {
                let mut replies = std::mem::take(&mut self.late);
                replies.extend(replies.clone());
                replies.push(wire.answer(call, 1, b""));
                return replies;
            }
            _ => {}
        }
        let mut replies = Vec::new();
        match habit {
            Habit::ReportsWithoutAnswering | Habit::LimitsBrightness => {}
            Habit::AcknowledgesLate => self.late.push(wire.answer(call, 0, b"")),
            _ => replies.push(wire.answer(call, 0, b"")),
        }
        for (number, value) in call.points() {
            let value = if habit == Habit::LimitsBrightness && number == 22 { 100.into() } else { value };
            if self.points.insert(number, value.clone()) != Some(value.clone()) || habit == Habit::ReportsWithoutAnswering {
                replies.push(wire.push(number, value));
            }
        }
        if habit == Habit::LimitsBrightness {
            replies.push(wire.answer(call, 0, b""));
        }
        replies
    }
}
