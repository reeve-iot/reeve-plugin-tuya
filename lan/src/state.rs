use std::collections::BTreeMap;

use serde_json::Value;

use crate::colour::{Colour, Format};
use crate::{Error, Fields};

const CHANNELS: std::ops::RangeInclusive<u8> = 1..=8;
const MODES: [&str; 8] = ["white", "colour", "scene", "music", "scene_1", "scene_2", "scene_3", "scene_4"];
const WHITE: &str = "white";
const COLOUR: &str = "colour";
const METER: [u8; 3] = [18, 19, 20];
const OLD_METER: [u8; 3] = [4, 5, 6];
const HIGHEST_VOLTAGE_IN_TENTHS: f64 = 5000.0;
const WARMEST_MIRED: f64 = 1_000_000.0 / 2000.0;
const COLDEST_MIRED: f64 = 1_000_000.0 / 6500.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Switch,
    Light(Option<Range>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    To255,
    To1000,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reading {
    Relays { channels: BTreeMap<u8, bool>, meter: Option<Meter> },
    Light(Light),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Meter {
    pub power: f64,
    pub voltage: f64,
    pub current: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Light {
    pub on: bool,
    pub brightness: Option<u8>,
    pub tone: Tone,
    pub dims: bool,
    pub tunes: bool,
    pub colours: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tone {
    White { kelvin: Option<u16> },
    Colour { hue: f64, saturation: f64 },
    Effect,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Change {
    pub channels: BTreeMap<u8, bool>,
    pub on: Option<bool>,
    pub brightness: Option<u8>,
    pub kelvin: Option<u16>,
    pub colour: Option<(f64, f64)>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct State {
    kind: Option<Kind>,
    was_a_light: bool,
    points: BTreeMap<u8, Value>,
}

#[derive(Clone, Copy)]
enum Layout {
    Relays { meter: Option<[u8; 3]> },
    Light(LightPoints),
}

#[derive(Clone, Copy)]
struct LightPoints {
    switch: u8,
    mode: Option<u8>,
    white: Option<u8>,
    warmth: Option<u8>,
    colour: Option<(u8, Format)>,
    range: Range,
}

impl State {
    pub fn new(kind: Option<Kind>) -> State {
        State { kind, ..State::default() }
    }

    pub fn update(&mut self, points: Fields) {
        self.points.extend(points.into_iter().filter_map(|(point, value)| Some((point.parse().ok()?, value))));
        self.was_a_light |= self.light_points().is_some();
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn reading(&self) -> Result<Reading, Error> {
        Ok(match self.layout()? {
            Layout::Relays { meter } => {
                Reading::Relays { channels: self.channels(), meter: meter.and_then(|points| self.measured(points)) }
            }
            Layout::Light(points) => Reading::Light(self.light(&points)),
        })
    }

    pub fn meter_points(&self) -> Option<[u8; 3]> {
        match self.layout() {
            Ok(Layout::Relays { meter }) => meter,
            _ => None,
        }
    }

    pub fn request(&self, change: &Change) -> Result<Fields, Error> {
        if self.is_empty() {
            return Err(Error::StateUnknown);
        }
        let request = match self.layout()? {
            Layout::Relays { .. } => self.switch(change)?,
            Layout::Light(points) => self.shine(&points, change)?,
        };
        Ok(request.into_iter().map(|(point, value)| (point.to_string(), value)).collect())
    }

    fn layout(&self) -> Result<Layout, Error> {
        let light = || self.light_points().map(Layout::Light);
        let relays = |meters: &[[u8; 3]]| {
            let meter = meters.iter().copied().find(|points| points.iter().all(|point| self.number(*point).is_some()));
            Layout::Relays { meter }
        };
        match self.kind {
            Some(Kind::Light(_)) => {
                light().or_else(|| self.dimmer_points().map(Layout::Light)).ok_or_else(|| Error::KindWrong(self.known()))
            }
            Some(Kind::Switch) if self.channels().is_empty() => Err(Error::KindWrong(self.known())),
            Some(Kind::Switch) => Ok(relays(&[METER, OLD_METER])),
            None => light()
                .or_else(|| self.is_a_metering_plug().then(|| relays(&[METER])))
                .ok_or_else(|| Error::KindUnknown(self.known())),
        }
    }

    fn is_a_metering_plug(&self) -> bool {
        self.flag(1).is_some() && METER.iter().all(|point| self.number(*point).is_some())
    }

    fn light_points(&self) -> Option<LightPoints> {
        let is_a_light = self.was_a_light || matches!(self.kind, Some(Kind::Light(_)));
        let is_mode = |point: u8| self.word(point).is_some_and(|mode| is_a_light || MODES.contains(&mode));
        if self.flag(20).is_some() && (is_mode(21) || (self.word(21).is_none() && self.number(22).is_some())) {
            return Some(LightPoints {
                switch: 20,
                mode: is_mode(21).then_some(21),
                white: self.number(22).map(|_| 22),
                warmth: self.number(23).map(|_| 23),
                colour: self.word(24).map(|_| (24, Format::Hsv)),
                range: self.range(Range::To1000),
            });
        }
        if self.flag(1).is_none() || !is_mode(2) {
            return None;
        }
        let colour = self.word(5).map(|text| (5, Format::of(text)));
        let range = self.range(self.reported_range(colour.map(|(_, format)| format)));
        Some(LightPoints {
            switch: 1,
            mode: Some(2),
            white: self.number(3).map(|_| 3),
            warmth: self.number(4).map(|_| 4),
            colour,
            range,
        })
    }

    fn dimmer_points(&self) -> Option<LightPoints> {
        self.flag(1)?;
        let range = self.range(Range::To1000);
        let plain = LightPoints { switch: 1, mode: None, white: None, warmth: None, colour: None, range };
        if self.number(2).is_some() {
            return Some(LightPoints { white: Some(2), ..plain });
        }
        self.number(3)?;
        let range = self.range(self.reported_range(None));
        Some(LightPoints { white: Some(3), warmth: self.number(4).map(|_| 4), range, ..plain })
    }

    fn range(&self, otherwise: Range) -> Range {
        match self.kind {
            Some(Kind::Light(Some(entered))) => entered,
            _ => otherwise,
        }
    }

    fn reported_range(&self, colour: Option<Format>) -> Range {
        let is_fine = colour == Some(Format::Hsv) || [3, 4].iter().any(|point| self.number(*point) > Some(255.0));
        if is_fine { Range::To1000 } else { Range::To255 }
    }

    fn channels(&self) -> BTreeMap<u8, bool> {
        CHANNELS.filter_map(|point| Some((point - CHANNELS.start(), self.flag(point)?))).collect()
    }

    fn measured(&self, [current, power, voltage]: [u8; 3]) -> Option<Meter> {
        let voltage = self.number(voltage)?;
        let parts = if voltage > HIGHEST_VOLTAGE_IN_TENTHS { 100.0 } else { 10.0 };
        Some(Meter { power: self.number(power)? / parts, voltage: voltage / parts, current: self.number(current)? / 1000.0 })
    }

    fn light(&self, points: &LightPoints) -> Light {
        let colour = self.colour(points);
        let white = points.white.and_then(|point| self.number(point)).map(|value| points.percent(value));
        let (brightness, tone) = match points.mode.and_then(|mode| self.word(mode)) {
            None | Some(WHITE) => (
                white,
                Tone::White { kelvin: points.warmth.and_then(|point| self.number(point)).map(|value| points.kelvin(value)) },
            ),
            Some(COLOUR) => match colour {
                Some(Colour { hue, saturation, brightness }) => {
                    (Some(percent(brightness)), Tone::Colour { hue, saturation: saturation * 100.0 })
                }
                None => (None, Tone::Effect),
            },
            Some(_) => (None, Tone::Effect),
        };
        Light {
            on: self.flag(points.switch) == Some(true),
            brightness,
            tone,
            dims: points.white.is_some() || points.colour.is_some(),
            tunes: points.warmth.is_some(),
            colours: points.colour.is_some(),
        }
    }

    fn colour(&self, points: &LightPoints) -> Option<Colour> {
        let (point, format) = points.colour?;
        format.read(self.word(point)?)
    }

    fn switch(&self, change: &Change) -> Result<BTreeMap<u8, Value>, Error> {
        let known = self.channels();
        if let Some(channel) = change.channels.keys().find(|channel| !known.contains_key(channel)) {
            return Err(Error::ChannelUnknown(*channel));
        }
        if change.channels.is_empty()
            || (&change.on, &change.brightness, &change.kelvin, &change.colour) != (&None, &None, &None, &None)
        {
            return Err(Error::NotALight);
        }
        Ok(change.channels.iter().map(|(channel, on)| (channel + CHANNELS.start(), Value::Bool(*on))).collect())
    }

    fn shine(&self, points: &LightPoints, change: &Change) -> Result<BTreeMap<u8, Value>, Error> {
        if let Some(channel) = change.channels.keys().next() {
            return Err(Error::ChannelUnknown(*channel));
        }
        if change.on == Some(false) {
            return Ok(BTreeMap::from([(points.switch, Value::Bool(false))]));
        }
        let now = self.light(points);
        let mode = points.mode.and_then(|mode| self.word(mode));
        let mut request: BTreeMap<u8, Value> = change.on.iter().map(|on| (points.switch, Value::Bool(*on))).collect();
        let set_mode = |wanted: &str, request: &mut BTreeMap<u8, Value>| {
            if let Some(point) = points.mode
                && mode != Some(wanted)
            {
                request.insert(point, wanted.into());
            }
        };

        let stays_coloured = matches!(now.tone, Tone::Colour { .. }) || points.white.is_none();
        let wants_colour = change.colour.is_some() || (change.kelvin.is_none() && change.brightness.is_some() && stays_coloured);
        if wants_colour {
            if change.kelvin.is_some() {
                return Err(Error::ColourAndTemperature);
            }
            let missing = if change.colour.is_some() { Error::NotColoured } else { Error::NotDimmable };
            let (point, format) = points.colour.ok_or(missing)?;
            let last = self.colour(points).map_or((0.0, 0.0), |colour| (colour.hue, colour.saturation * 100.0));
            let (hue, saturation) = change.colour.unwrap_or(last);
            let brightness = change.brightness.or(now.brightness).unwrap_or(100).clamp(1, 100);
            set_mode(COLOUR, &mut request);
            let colour = Colour { hue, saturation: saturation / 100.0, brightness: f64::from(brightness) / 100.0 };
            request.insert(point, format.write(&colour).into());
            return Ok(request);
        }
        if let Some(kelvin) = change.kelvin {
            let point = points.warmth.ok_or(Error::NotTunable)?;
            set_mode(WHITE, &mut request);
            request.insert(point, points.warmth(kelvin).into());
        }
        if let Some(brightness) = change.brightness {
            let point = points.white.ok_or(Error::NotDimmable)?;
            set_mode(WHITE, &mut request);
            request.insert(point, points.raw(brightness).into());
        }
        Ok(request)
    }

    fn flag(&self, point: u8) -> Option<bool> {
        self.points.get(&point)?.as_bool()
    }

    fn number(&self, point: u8) -> Option<f64> {
        self.points.get(&point)?.as_f64()
    }

    fn word(&self, point: u8) -> Option<&str> {
        self.points.get(&point)?.as_str()
    }

    fn known(&self) -> String {
        self.points.keys().map(u8::to_string).collect::<Vec<_>>().join(", ")
    }
}

impl Range {
    fn ends(self) -> (f64, f64) {
        match self {
            Range::To255 => (25.0, 255.0),
            Range::To1000 => (10.0, 1000.0),
        }
    }
}

impl LightPoints {
    fn percent(&self, value: f64) -> u8 {
        let (darkest, brightest) = self.range.ends();
        percent((value - darkest) / (brightest - darkest))
    }

    fn raw(&self, percent: u8) -> i64 {
        let (darkest, brightest) = self.range.ends();
        (darkest + f64::from(percent.clamp(1, 100)) / 100.0 * (brightest - darkest)).round() as i64
    }

    fn kelvin(&self, value: f64) -> u16 {
        let (_, brightest) = self.range.ends();
        let mired = WARMEST_MIRED - (value / brightest).clamp(0.0, 1.0) * (WARMEST_MIRED - COLDEST_MIRED);
        (1_000_000.0 / mired).round() as u16
    }

    fn warmth(&self, kelvin: u16) -> i64 {
        let (_, brightest) = self.range.ends();
        let mired = (1_000_000.0 / f64::from(kelvin)).clamp(COLDEST_MIRED, WARMEST_MIRED);
        ((WARMEST_MIRED - mired) / (WARMEST_MIRED - COLDEST_MIRED) * brightest).round() as i64
    }
}

fn percent(part: f64) -> u8 {
    (part * 100.0).round().clamp(1.0, 100.0) as u8
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn state(kind: Option<Kind>, points: Value) -> State {
        let mut state = State::new(kind);
        state.update(points.as_object().unwrap().clone());
        state
    }

    fn light(state: &State) -> Light {
        match state.reading() {
            Ok(Reading::Light(light)) => light,
            other => panic!("a light, not {other:?}"),
        }
    }

    fn sent(state: &State, change: Change) -> Value {
        Value::Object(state.request(&change).unwrap())
    }

    fn home_assistant(list: &str) -> Vec<Value> {
        let cases: Value = serde_json::from_str(include_str!("../tests/home-assistant.json")).unwrap();
        cases[list].as_array().unwrap().clone()
    }

    #[test]
    fn lights_read_as_in_home_assistant_except_for_effects() {
        for case in home_assistant("lights") {
            let light = light(&state(Some(Kind::Light(None)), case["points"].clone()));
            let brightness = case["brightness"].as_f64().unwrap() / 2.55;

            assert!(light.on, "{case}");
            match light.tone {
                Tone::Effect => assert_eq!((&case["points"]["21"], light.brightness), (&json!("scene"), None)),
                Tone::White { kelvin } => {
                    assert!((f64::from(light.brightness.unwrap()) - brightness).abs() <= 1.0, "{light:?} {case}");
                    assert_eq!(kelvin.map(f64::from), case["kelvin"].as_f64(), "{case}");
                }
                Tone::Colour { hue, saturation } => {
                    assert!((f64::from(light.brightness.unwrap()) - brightness).abs() <= 1.0, "{light:?} {case}");
                    assert!((hue - case["colour"][0].as_f64().unwrap()).abs() <= 1.0, "{light:?} {case}");
                    assert!((saturation - case["colour"][1].as_f64().unwrap()).abs() <= 1.0, "{light:?} {case}");
                }
            }
        }
    }

    #[test]
    fn meters_read_as_in_home_assistant_unless_the_cloud_declares_tenths_as_whole_units() {
        let mut corrected = 0;
        for case in home_assistant("meters") {
            let Ok(Reading::Relays { meter: Some(meter), .. }) = state(None, case["points"].clone()).reading() else {
                panic!("a meter: {case}")
            };
            let close = |ours: f64, theirs: &str, parts: f64| (ours - case[theirs].as_f64().unwrap() / parts).abs() < 1e-9;
            let declared_whole = |field: &str, point: &str| case[field].as_f64() == case["points"][point].as_f64();
            let parts = |field: &str, point: &str| if declared_whole(field, point) { 10.0 } else { 1.0 };

            assert!(close(meter.current, "current", 1.0), "{case}");
            assert!(close(meter.voltage, "voltage", parts("voltage", "20")), "{case}");
            assert!(close(meter.power, "power", parts("power", "19")), "{case}");
            assert!(meter.voltage < 260.0, "{case}");
            corrected += usize::from(meter.power > 0.0 && declared_whole("power", "19"));
        }
        assert!(corrected > 0);
    }

    #[test]
    fn a_meter_in_hundredths_is_told_by_its_voltage() {
        let state = state(None, json!({"1": true, "18": 1000, "19": 23000, "20": 23010}));

        let meter = Some(Meter { power: 230.0, voltage: 230.1, current: 1.0 });
        assert_eq!(state.reading(), Ok(Reading::Relays { channels: BTreeMap::from([(0, true)]), meter }));
    }

    #[test]
    fn a_plug_of_the_first_generation_measures_once_its_type_is_given() {
        let points = json!({"1": true, "2": 0, "4": 862, "5": 1988, "6": 2393});

        assert!(matches!(state(None, points.clone()).reading(), Err(Error::KindUnknown(_))));
        let state = state(Some(Kind::Switch), points);
        assert_eq!(state.meter_points(), Some([4, 5, 6]));
    }

    #[test]
    fn devices_that_only_resemble_a_known_one_are_not_guessed_at() {
        for points in [
            json!({"1": true, "2": "nature", "3": 5, "5": "off"}),
            json!({"1": true, "2": 21, "3": 19}),
            json!({"1": false, "101": 3}),
            json!({"1": false, "9": 0}),
            json!({"1": "open", "2": 100}),
            json!({"16": true, "1": 4614}),
            json!({"20": 5}),
        ] {
            assert!(matches!(state(None, points.clone()).reading(), Err(Error::KindUnknown(_))), "{points}");
        }
    }

    #[test]
    fn a_light_stays_one_in_a_mode_nobody_has_heard_of() {
        for (switch, mode, white, word) in [("20", "21", "22", "static"), ("1", "2", "3", "scene_9")] {
            let mut state = state(None, json!({switch: true, mode: "white", white: 200}));
            state.update(json!({mode: word}).as_object().unwrap().clone());

            assert_eq!(light(&state).tone, Tone::Effect);
            assert_eq!(sent(&state, Change { brightness: Some(100), ..Change::default() })[mode], "white");
        }
    }

    #[test]
    fn a_type_that_does_not_fit_is_refused_with_the_data_points() {
        let cover = json!({"1": "open", "2": 100});

        assert_eq!(state(Some(Kind::Switch), cover.clone()).reading(), Err(Error::KindWrong("1, 2".into())));
        assert_eq!(state(Some(Kind::Light(None)), cover).reading(), Err(Error::KindWrong("1, 2".into())));
    }

    #[test]
    fn every_brightness_and_temperature_survives_the_way_to_the_light_and_back() {
        for points in [json!({"20": true, "21": "white", "22": 10, "23": 0}), json!({"1": true, "2": "white", "3": 25, "4": 0})] {
            for percent in 1..=100 {
                let mut state = state(None, points.clone());
                state.update(state.request(&Change { brightness: Some(percent), ..Change::default() }).unwrap());
                assert_eq!(light(&state).brightness, Some(percent));
            }
            for kelvin in [2000_u16, 2700, 4000, 6500] {
                let mut state = state(None, points.clone());
                state.update(state.request(&Change { kelvin: Some(kelvin), ..Change::default() }).unwrap());
                let Tone::White { kelvin: Some(read) } = light(&state).tone else { panic!("a white light") };
                assert!(read.abs_diff(kelvin) <= 30, "{kelvin} K came back as {read} K");
            }
        }
    }

    #[test]
    fn a_light_uses_the_range_that_is_entered_for_it() {
        let half = Change { brightness: Some(50), ..Change::default() };
        for (points, range, brightness, wanted) in [
            (json!({"1": true, "2": 255, "3": 25}), Range::To255, 100, json!({"2": 140})),
            (json!({"1": true, "3": 255}), Range::To1000, 25, json!({"3": 505})),
            (json!({"1": true, "2": "white", "3": 255, "4": 0}), Range::To1000, 25, json!({"3": 505})),
            (json!({"1": true, "2": "white", "3": 255, "5": "000003e803e8"}), Range::To255, 100, json!({"3": 140})),
            (json!({"20": true, "21": "white", "22": 255, "23": 0}), Range::To255, 100, json!({"22": 140})),
        ] {
            let state = state(Some(Kind::Light(Some(range))), points.clone());

            assert_eq!(light(&state).brightness, Some(brightness), "{points}");
            assert_eq!(sent(&state, half.clone()), wanted, "{points}");
        }
    }

    #[test]
    fn the_range_that_is_entered_holds_for_the_colour_temperature_too() {
        let cold = Change { kelvin: Some(6500), ..Change::default() };
        let state = state(Some(Kind::Light(Some(Range::To255))), json!({"20": true, "21": "white", "22": 255, "23": 255}));

        assert_eq!(light(&state).tone, Tone::White { kelvin: Some(6500) });
        assert_eq!(sent(&state, cold), json!({"23": 255}));
    }

    #[test]
    fn a_change_touches_only_what_it_has_to() {
        let white = state(None, json!({"20": true, "21": "white", "22": 505, "23": 0, "24": "007803e803e8"}));
        assert_eq!(sent(&white, Change { brightness: Some(100), ..Change::default() }), json!({"22": 1000}));
        assert_eq!(sent(&white, Change { on: Some(false), brightness: Some(9), ..Change::default() }), json!({"20": false}));

        let coloured = state(None, json!({"20": true, "21": "colour", "22": 505, "23": 0, "24": "007803e803e8"}));
        assert_eq!(sent(&coloured, Change { brightness: Some(20), ..Change::default() }), json!({"24": "007803e800c8"}));
        assert_eq!(sent(&coloured, Change { kelvin: Some(6500), ..Change::default() }), json!({"21": "white", "23": 1000}));

        let scene = state(None, json!({"20": true, "21": "scene", "22": 505, "24": "007803e803e8"}));
        assert_eq!(sent(&scene, Change { brightness: Some(100), ..Change::default() }), json!({"21": "white", "22": 1000}));

        let only_colours = state(None, json!({"20": true, "21": "scene", "24": "007803e803e8"}));
        assert_eq!(
            sent(&only_colours, Change { brightness: Some(50), ..Change::default() }),
            json!({"21": "colour", "24": "007803e801f4"})
        );
    }

    #[test]
    fn a_change_the_device_cannot_make_is_refused() {
        let bulb = state(None, json!({"20": true, "22": 505}));
        let switch = state(Some(Kind::Switch), json!({"1": true}));
        let colour = Change { colour: Some((0.0, 100.0)), ..Change::default() };

        assert_eq!(bulb.request(&colour), Err(Error::NotColoured));
        assert_eq!(bulb.request(&Change { kelvin: Some(4000), ..Change::default() }), Err(Error::NotTunable));
        assert_eq!(bulb.request(&Change { kelvin: Some(4000), ..colour.clone() }), Err(Error::ColourAndTemperature));
        assert_eq!(switch.request(&colour), Err(Error::NotALight));
        assert_eq!(State::new(None).request(&colour), Err(Error::StateUnknown));
    }
}
