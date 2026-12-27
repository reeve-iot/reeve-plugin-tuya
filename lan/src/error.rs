use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    KeyWrong,
    NotAccepted,
    NoState,
    Silent,
    Unanswered,
    Stopped,
    Closed,
    Unreadable,
    UnsupportedVersion(String),
    KindUnknown(String),
    KindWrong(String),
    UnknownDevice,
    AddressUnknown,
    NotConnected,
    StateUnknown,
    ChannelUnknown(u8),
    NotDimmable,
    NotColoured,
    NotTunable,
    ColourAndTemperature,
    NotALight,
    Unreachable(String),
    Refused(u32),
    Unconfirmed,
    NotApplied,
    KeyDoubtful,
    GivenUp,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::KeyWrong => {
                write!(f, "the local key does not open the messages of the device; it changes when the device is paired again")
            }
            Error::NotAccepted => write!(
                f,
                "the device takes the connection but does not answer; the local key is wrong, or another program holds the only local connection the device allows"
            ),
            Error::NoState => write!(f, "the device is connected but does not tell its state"),
            Error::Silent => write!(f, "the plugin closed the connection, because the device stopped answering"),
            Error::Unanswered => {
                write!(f, "the plugin closed the connection, because the device did not answer a command in time")
            }
            Error::Stopped => write!(f, "the plugin closed its connections"),
            Error::Closed => write!(f, "the device closed the connection; another program may hold the only one it allows"),
            Error::Unreadable => write!(
                f,
                "the plugin closed the connection, because the device sent a message that is damaged or not of the Tuya protocol"
            ),
            Error::UnsupportedVersion(version) => {
                write!(f, "version '{}' of the Tuya protocol is not supported", version.escape_debug())
            }
            Error::KindUnknown(points) => {
                write!(f, "the data points {points} do not tell what the device is; enter its type, switch or light")
            }
            Error::KindWrong(points) => write!(f, "the data points {points} do not fit the type entered for the device"),
            Error::UnknownDevice => write!(f, "the device is not known"),
            Error::AddressUnknown => write!(f, "the device has not announced itself on the network and no address is configured"),
            Error::NotConnected => write!(f, "the device is not connected"),
            Error::StateUnknown => write!(f, "the device has not reported its state yet"),
            Error::ChannelUnknown(channel) => write!(f, "the device has no channel {}", u16::from(*channel) + 1),
            Error::NotDimmable => write!(f, "the device cannot be dimmed"),
            Error::NotColoured => write!(f, "the light has no colours"),
            Error::NotTunable => write!(f, "the light has no colour temperature"),
            Error::ColourAndTemperature => write!(f, "a light shows either a colour or a colour temperature, not both"),
            Error::NotALight => write!(f, "the device is not a light"),
            Error::Unreachable(reason) => write!(f, "the device cannot be reached: {reason}"),
            Error::Refused(code) => write!(f, "the device refused the command with code {code}"),
            Error::Unconfirmed => write!(f, "the device did not confirm the command"),
            Error::NotApplied => write!(f, "the device acknowledged the command but does not report the new values"),
            Error::KeyDoubtful => write!(
                f,
                "the device did not take the command; with version 3.1 of the protocol a wrong local key shows only here, so check the key"
            ),
            Error::GivenUp => write!(f, "the command was given up before its turn came"),
        }
    }
}

impl std::error::Error for Error {}
