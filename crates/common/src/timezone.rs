
#[derive(Debug, thiserror::Error)]
pub enum TimezoneError {
    #[error("Invalid or unavailable TZDB timezone: {value}")]
    InvalidTzdb {
        value: String,
        #[source]
        source: jiff::Error,
    },

    #[error("Invalid POSIX timezone: {value}")]
    InvalidPosix {
        value: String,
        #[source]
        source: jiff::Error,
    },
}


#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TzdbTimezone(String);

impl TzdbTimezone {
    pub fn new(
        value: impl Into<String>,
    ) -> Result<Self, TimezoneError> {
        let value = value.into();

        jiff::tz::TimeZone::get(value.as_str())
            .map_err(|source| TimezoneError::InvalidTzdb {
                value: value.clone(),
                source,
            })?;

        Ok(Self(value))
    }
}


#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PosixTimezone(String);

impl PosixTimezone {
    pub fn new(
        value: impl Into<String>,
    ) -> Result<Self, TimezoneError> {
        let value = value.into();

        jiff::tz::TimeZone::posix(value.as_str())
            .map_err(|source| TimezoneError::InvalidPosix {
                value: value.clone(),
                source,
            })?;


        Ok(Self(value))
    }
}

macro_rules! impl_string_newtype {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl $ty {
                pub fn as_str(&self) -> &str {
                    &self.0
                }
            }

            impl AsRef<str> for $ty {
                fn as_ref(&self) -> &str {
                    self.as_str()
                }
            }
        )+
    };
}

impl_string_newtype!(
    TzdbTimezone,
    PosixTimezone,
);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DhcpTimezone {
    TZDB(TzdbTimezone),
    Posix(PosixTimezone),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct InterfaceTimezone {
    interface: String,
    dhcp_timezone: DhcpTimezone,
}
