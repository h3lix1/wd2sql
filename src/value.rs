// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2022  Philipp Emanuel Weidmann <pew@worldwidemann.com>

use chrono::{DateTime, Utc};
use lazy_static::lazy_static;
use rusqlite::{Connection, Statement};
use wikidata::ClaimValueData;

use crate::{
    id::{f_id, l_id, p_id, q_id, s_id},
    ENGLISH,
};
use wikidata::Lang;

lazy_static! {
    pub static ref VALUE_TYPES: Vec<Value> = vec![
        Value::String(String::new()),
        Value::Entity(0),
        Value::Coordinates {
            latitude: 0.0,
            longitude: 0.0,
            precision: 0.0,
            globe_id: 0,
        },
        Value::Quantity {
            amount: 0.0,
            lower_bound: None,
            upper_bound: None,
            unit_id: None,
        },
        Value::Time {
            time: Default::default(),
            precision: 0,
        },
        Value::None,
        Value::Unknown,
    ];
}

#[derive(Clone, Copy)]
pub enum IndexingStrategy {
    Lean,
}

impl IndexingStrategy {
    fn index_columns(self, table_name: &str) -> &'static [&'static str] {
        match self {
            Self::Lean => match table_name {
                "meta" => &["id", "label", "description"],
                "sitelinks" => &["id", "sitename"],
                "string" => &["id", "property_id", "string"],
                "entity" => &["id", "property_id", "entity_id"],
                "coordinates" => &["id", "property_id"],
                "quantity" => &["id", "property_id"],
                "time" => &["id", "property_id"],
                "none" => &["id", "property_id"],
                "unknown" => &["id", "property_id"],
                _ => &["id", "property_id"],
            },
        }
    }

    pub fn create_indices(self, connection: &Connection, table_name: &str) -> rusqlite::Result<()> {
        for column_name in self.index_columns(table_name).iter() {
            connection.execute_batch(&format!(
                "CREATE INDEX IF NOT EXISTS {}_{}_index ON {} ({});",
                table_name, column_name, table_name, column_name,
            ))?;
        }

        Ok(())
    }
}

impl std::fmt::Display for IndexingStrategy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lean => write!(f, "lean"),
        }
    }
}

pub enum Value {
    String(String),
    Entity(u64),
    Coordinates {
        latitude: f64,
        longitude: f64,
        precision: f64,
        globe_id: u64,
    },
    Quantity {
        amount: f64,
        lower_bound: Option<f64>,
        upper_bound: Option<f64>,
        unit_id: Option<u64>,
    },
    Time {
        time: DateTime<Utc>,
        precision: u8,
    },
    None,
    Unknown,
}

pub struct PreparedValueStatements<'conn> {
    string: Statement<'conn>,
    entity: Statement<'conn>,
    coordinates: Statement<'conn>,
    quantity: Statement<'conn>,
    time: Statement<'conn>,
    none: Statement<'conn>,
    unknown: Statement<'conn>,
    sitelinks: Statement<'conn>,
}

impl<'conn> PreparedValueStatements<'conn> {
    pub fn prepare(connection: &'conn Connection) -> rusqlite::Result<Self> {
        Ok(Self {
            string: connection
                .prepare("INSERT INTO string (id, property_id, string) VALUES (?1, ?2, ?3)")?,
            entity: connection
                .prepare("INSERT INTO entity (id, property_id, entity_id) VALUES (?1, ?2, ?3)")?,
            coordinates: connection.prepare(
                "INSERT INTO coordinates (id, property_id, latitude, longitude, precision, globe_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?,
            quantity: connection.prepare(
                "INSERT INTO quantity (id, property_id, amount, lower_bound, upper_bound, unit_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?,
            time: connection
                .prepare("INSERT INTO time (id, property_id, time, precision) VALUES (?1, ?2, ?3, ?4)")?,
            none: connection.prepare("INSERT INTO none (id, property_id) VALUES (?1, ?2)")?,
            unknown: connection
                .prepare("INSERT INTO unknown (id, property_id) VALUES (?1, ?2)")?,
            sitelinks: connection
                .prepare("INSERT INTO sitelinks (id, sitename, title) VALUES (?1, ?2, ?3)")?,
        })
    }

    pub fn store_sitelink(&mut self, id: u64, sitename: &str, title: &str) -> rusqlite::Result<()> {
        self.sitelinks.execute((id, sitename, title))?;
        Ok(())
    }
}

impl Value {
    fn table_definition(&self) -> (String, Vec<(String, String)>) {
        use Value::*;

        let (table_name, mut value_columns) = match self {
            String(_) => (
                "string".to_owned(),
                vec![("string".to_owned(), "TEXT NOT NULL".to_owned())],
            ),
            Entity(_) => (
                "entity".to_owned(),
                vec![("entity_id".to_owned(), "INTEGER NOT NULL".to_owned())],
            ),
            Coordinates { .. } => (
                "coordinates".to_owned(),
                vec![
                    ("latitude".to_owned(), "REAL NOT NULL".to_owned()),
                    ("longitude".to_owned(), "REAL NOT NULL".to_owned()),
                    ("precision".to_owned(), "REAL NOT NULL".to_owned()),
                    ("globe_id".to_owned(), "INTEGER NOT NULL".to_owned()),
                ],
            ),
            Quantity { .. } => (
                "quantity".to_owned(),
                vec![
                    ("amount".to_owned(), "REAL NOT NULL".to_owned()),
                    ("lower_bound".to_owned(), "REAL".to_owned()),
                    ("upper_bound".to_owned(), "REAL".to_owned()),
                    ("unit_id".to_owned(), "INTEGER".to_owned()),
                ],
            ),
            Time { .. } => (
                "time".to_owned(),
                vec![
                    ("time".to_owned(), "DATETIME NOT NULL".to_owned()),
                    ("precision".to_owned(), "INTEGER NOT NULL".to_owned()),
                ],
            ),
            None => ("none".to_owned(), vec![]),
            Unknown => ("unknown".to_owned(), vec![]),
        };

        let mut columns = vec![
            ("id".to_owned(), "INTEGER NOT NULL".to_owned()),
            ("property_id".to_owned(), "INTEGER NOT NULL".to_owned()),
        ];

        columns.append(&mut value_columns);

        (table_name, columns)
    }

    pub fn create_table(&self, connection: &Connection) -> rusqlite::Result<()> {
        let (table_name, columns) = self.table_definition();

        connection.execute_batch(&format!(
            "CREATE TABLE {} ({});",
            table_name,
            columns
                .iter()
                .map(|(column_name, column_type)| format!("{} {}", column_name, column_type))
                .collect::<Vec<_>>()
                .join(", "),
        ))
    }

    pub fn create_indices(
        &self,
        connection: &Connection,
        index_strategy: IndexingStrategy,
    ) -> rusqlite::Result<()> {
        let (table_name, _) = self.table_definition();
        index_strategy.create_indices(connection, &table_name)
    }

    pub fn store(
        &self,
        prepared_statements: &mut PreparedValueStatements<'_>,
        id: u64,
        property_id: u64,
    ) -> rusqlite::Result<()> {
        use Value::*;

        match self {
            String(string) => {
                prepared_statements
                    .string
                    .execute((id, property_id, string))?;
            }
            Entity(entity_id) => {
                prepared_statements
                    .entity
                    .execute((id, property_id, entity_id))?;
            }
            Coordinates {
                latitude,
                longitude,
                precision,
                globe_id,
            } => {
                prepared_statements.coordinates.execute((
                    id,
                    property_id,
                    latitude,
                    longitude,
                    precision,
                    globe_id,
                ))?;
            }
            Quantity {
                amount,
                lower_bound,
                upper_bound,
                unit_id,
            } => {
                prepared_statements.quantity.execute((
                    id,
                    property_id,
                    amount,
                    lower_bound,
                    upper_bound,
                    unit_id,
                ))?;
            }
            Time { time, precision } => {
                prepared_statements
                    .time
                    .execute((id, property_id, time, precision))?;
            }
            None => {
                prepared_statements.none.execute((id, property_id))?;
            }
            Unknown => {
                prepared_statements.unknown.execute((id, property_id))?;
            }
        }

        Ok(())
    }
}

impl Value {
    pub fn from_claim_value_data(
        claim_value_data: ClaimValueData,
        text_language: &Lang,
    ) -> Option<Self> {
        use ClaimValueData::*;

        match claim_value_data {
            CommonsMedia(string) => Some(Self::String(string)),
            GlobeCoordinate {
                lat,
                lon,
                precision,
                globe,
            } => Some(Self::Coordinates {
                latitude: lat,
                longitude: lon,
                precision,
                globe_id: q_id(globe),
            }),
            Item(id) => Some(Self::Entity(q_id(id))),
            Property(id) => Some(Self::Entity(p_id(id))),
            String(string) => Some(Self::String(string)),
            MonolingualText(text) => Some(Self::String(text.text)),
            MultilingualText(texts) => {
                for text in texts {
                    if text.lang.0 == text_language.0 {
                        return Some(Self::String(text.text));
                    }
                }
                None
            }
            ExternalID(string) => Some(Self::String(string)),
            Quantity {
                amount,
                lower_bound,
                upper_bound,
                unit,
            } => Some(Self::Quantity {
                amount,
                lower_bound,
                upper_bound,
                unit_id: unit.map(q_id),
            }),
            DateTime {
                date_time,
                precision,
            } => Some(Self::Time {
                time: date_time,
                precision,
            }),
            Url(string) => Some(Self::String(string)),
            MathExpr(string) => Some(Self::String(string)),
            GeoShape(string) => Some(Self::String(string)),
            MusicNotation(string) => Some(Self::String(string)),
            TabularData(string) => Some(Self::String(string)),
            Lexeme(id) => Some(Self::Entity(l_id(id))),
            Form(id) => Some(Self::Entity(f_id(id))),
            Sense(id) => Some(Self::Entity(s_id(id))),
            NoValue => Some(Self::None),
            UnknownValue => Some(Self::Unknown),
        }
    }
}

impl From<ClaimValueData> for Value {
    fn from(claim_value_data: ClaimValueData) -> Self {
        Self::from_claim_value_data(claim_value_data, &ENGLISH).unwrap_or(Self::Unknown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use wikidata::{ClaimValueData, Lang, Qid, Text};

    #[test]
    fn maps_string_values() {
        assert!(matches!(
            Value::from(ClaimValueData::String("test".to_string())),
            Value::String(string) if string == "test"
        ));
    }

    #[test]
    fn maps_entity_values() {
        assert!(matches!(
            Value::from(ClaimValueData::Item(Qid(99))),
            Value::Entity(99)
        ));
    }

    #[test]
    fn maps_multilingual_text_with_english_text() {
        let value = Value::from(ClaimValueData::MultilingualText(vec![
            Text {
                text: "hallo".to_string(),
                lang: Lang("de".to_string()),
            },
            Text {
                text: "hello".to_string(),
                lang: Lang("en".to_string()),
            },
        ]));
        assert!(matches!(value, Value::String(string) if string == "hello"));
    }

    #[test]
    fn maps_multilingual_text_without_english_to_none() {
        let value = Value::from_claim_value_data(
            ClaimValueData::MultilingualText(vec![Text {
                text: "bonjour".to_string(),
                lang: Lang("fr".to_string()),
            }]),
            &Lang("en".to_string()),
        );
        assert!(value.is_none());
    }

    #[test]
    fn maps_multilingual_text_with_selected_language() {
        let value = Value::from_claim_value_data(
            ClaimValueData::MultilingualText(vec![
                Text {
                    text: "bonjour".to_string(),
                    lang: Lang("fr".to_string()),
                },
                Text {
                    text: "ciao".to_string(),
                    lang: Lang("it".to_string()),
                },
            ]),
            &Lang("it".to_string()),
        );
        assert!(matches!(value, Some(Value::String(string)) if string == "ciao"));
    }

    #[test]
    fn multilingual_text_without_english_is_not_written_to_none_table() {
        let connection = Connection::open_in_memory().expect("failed to open in-memory sqlite");

        for value_type in VALUE_TYPES.iter() {
            value_type
                .create_table(&connection)
                .expect("failed to create table");
        }

        let value = Value::from_claim_value_data(
            ClaimValueData::MultilingualText(vec![Text {
                text: "bonjour".to_string(),
                lang: Lang("fr".to_string()),
            }]),
            &Lang("en".to_string()),
        );
        assert!(value.is_none());

        let none_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM none", (), |row| row.get(0))
            .expect("none table should be queryable");
        assert_eq!(none_count, 0);
    }

    #[test]
    fn stores_values_with_reused_prepared_statements() {
        let connection = Connection::open_in_memory().expect("failed to open in-memory sqlite");

        crate::create_tables(&connection).expect("failed to create tables");

        let mut statements =
            PreparedValueStatements::prepare(&connection).expect("failed to prepare statements");

        Value::String("string".to_string())
            .store(&mut statements, 1, 10)
            .expect("failed to insert string value");
        Value::Entity(99)
            .store(&mut statements, 1, 11)
            .expect("failed to insert entity value");
        Value::Coordinates {
            latitude: 1.23,
            longitude: 4.56,
            precision: 0.1,
            globe_id: 7,
        }
        .store(&mut statements, 1, 12)
        .expect("failed to insert coordinates value");
        Value::Quantity {
            amount: 42.0,
            lower_bound: Some(41.0),
            upper_bound: Some(43.0),
            unit_id: Some(2),
        }
        .store(&mut statements, 1, 13)
        .expect("failed to insert quantity value");
        Value::Time {
            time: chrono::Utc::now(),
            precision: 11,
        }
        .store(&mut statements, 1, 14)
        .expect("failed to insert time value");
        Value::None
            .store(&mut statements, 1, 15)
            .expect("failed to insert none value");
        Value::Unknown
            .store(&mut statements, 1, 16)
            .expect("failed to insert unknown value");

        let string_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM string WHERE id = 1", (), |row| {
                row.get(0)
            })
            .expect("string count query should work");
        assert_eq!(string_count, 1);
    }
}
