const FINE: f64 = 1000.0;
const COARSE: f64 = 255.0;
const LENGTH_OF_HSV: usize = 12;
const LENGTH_OF_RGB_AND_HSV: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Colour {
    pub hue: f64,
    pub saturation: f64,
    pub brightness: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Format {
    Hsv,
    RgbAndHsv,
}

impl Format {
    pub fn of(text: &str) -> Format {
        if text.len() == LENGTH_OF_HSV { Format::Hsv } else { Format::RgbAndHsv }
    }

    pub fn read(self, text: &str) -> Option<Colour> {
        let part = |from: usize, to: usize| u16::from_str_radix(text.get(from..to)?, 16).ok().map(f64::from);
        match self {
            Format::Hsv if text.len() == LENGTH_OF_HSV => {
                Some(Colour { hue: part(0, 4)?, saturation: part(4, 8)? / FINE, brightness: part(8, 12)? / FINE })
            }
            Format::RgbAndHsv if text.len() == LENGTH_OF_RGB_AND_HSV => {
                Some(Colour { hue: part(6, 10)?, saturation: part(10, 12)? / COARSE, brightness: part(12, 14)? / COARSE })
            }
            _ => None,
        }
    }

    pub fn write(self, colour: &Colour) -> String {
        let hue = colour.hue.rem_euclid(360.0).round() as u16;
        let scaled = |part: f64, most: f64| (part.clamp(0.0, 1.0) * most).round() as u16;
        match self {
            Format::Hsv => format!("{hue:04x}{:04x}{:04x}", scaled(colour.saturation, FINE), scaled(colour.brightness, FINE)),
            Format::RgbAndHsv => {
                let [red, green, blue] = rgb(colour).map(|part| scaled(part, COARSE));
                let (saturation, brightness) = (scaled(colour.saturation, COARSE), scaled(colour.brightness, COARSE));
                format!("{red:02x}{green:02x}{blue:02x}{hue:04x}{saturation:02x}{brightness:02x}")
            }
        }
    }
}

fn rgb(colour: &Colour) -> [f64; 3] {
    [5.0, 3.0, 1.0].map(|offset: f64| {
        let position = (offset + colour.hue / 60.0).rem_euclid(6.0);
        let part = position.min(4.0 - position).clamp(0.0, 1.0);
        colour.brightness * (1.0 - colour.saturation * part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_primary_colours_in_both_formats() {
        for (hue, fine, coarse) in [
            (0.0, "000003e803e8", "ff00000000ffff"),
            (120.0, "007803e803e8", "00ff000078ffff"),
            (240.0, "00f003e803e8", "0000ff00f0ffff"),
        ] {
            let colour = Colour { hue, saturation: 1.0, brightness: 1.0 };

            assert_eq!((Format::Hsv.write(&colour), Format::RgbAndHsv.write(&colour)), (fine.into(), coarse.into()));
            assert_eq!((Format::Hsv.read(fine), Format::RgbAndHsv.read(coarse)), (Some(colour), Some(colour)));
        }
    }

    #[test]
    fn a_text_that_is_no_colour_has_none() {
        for text in ["", "007803e8", "zz7803e803e8", "00780\u{e9}e803e8"] {
            assert_eq!(Format::of(text).read(text), None, "{text}");
        }
    }
}
