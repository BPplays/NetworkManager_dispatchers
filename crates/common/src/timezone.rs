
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

            impl serde::Serialize for $ty {
                fn serialize<S>(
                    &self,
                    serializer: S,
                ) -> Result<S::Ok, S::Error>
                where
                    S: serde::Serializer,
                {
                    serializer.serialize_str(self.as_str())
                }
            }

            impl<'de> serde::Deserialize<'de> for $ty {
                fn deserialize<D>(
                    deserializer: D,
                ) -> Result<Self, D::Error>
                where
                    D: serde::Deserializer<'de>,
                {
                    let value =
                        <String as serde::Deserialize>::deserialize(deserializer)?;

                    Self::new(value)
                        .map_err(serde::de::Error::custom)
                }
            }
        )+
    };
}

impl_string_newtype!(
    TzdbTimezone,
    PosixTimezone,
);

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(tag = "kind", content = "value")]
pub enum DhcpTimezone {
    TZDB(TzdbTimezone),
    Posix(PosixTimezone),
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct InterfaceTimezone {
    pub version: u32,
    pub interface: String,
    pub dhcp_timezone: DhcpTimezone,
    pub expires: jiff::Timestamp,
}
