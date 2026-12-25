// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2022  Philipp Emanuel Weidmann <pew@worldwidemann.com>

use wikidata::{Fid, Lid, Pid, Qid, Sid, WikiId};

pub fn q_id(id: Qid) -> u64 {
    id.0
}

pub fn p_id(id: Pid) -> u64 {
    id.0 + 1_000_000_000
}

pub fn l_id(id: Lid) -> u64 {
    id.0 + 2_000_000_000
}

pub fn e_id(id: u64) -> u64 {
    id + 3_000_000_000
}

pub fn f_id(id: Fid) -> u64 {
    l_id(id.0) + (id.1 as u64 * 100_000_000_000)
}

pub fn s_id(id: Sid) -> u64 {
    l_id(id.0) + (id.1 as u64 * 100_000_000_000) + 10_000_000_000
}

pub fn entity_id_to_u64(id: WikiId) -> Option<u64> {
    use WikiId::*;

    match id {
        EntityId(id) => Some(q_id(id)),
        PropertyId(id) => Some(p_id(id)),
        LexemeId(id) => Some(l_id(id)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wikidata::{Fid, Lid, Pid, Qid, Sid};

    #[test]
    fn encodes_entity_id_as_integer_part() {
        assert_eq!(q_id(Qid(42)), 42);
    }

    #[test]
    fn encodes_property_id_with_offset() {
        assert_eq!(p_id(Pid(31)), 1_000_000_031);
    }

    #[test]
    fn encodes_lexeme_id_with_offset() {
        assert_eq!(l_id(Lid(7)), 2_000_000_007);
    }

    #[test]
    fn encodes_entity_schema_id_with_offset() {
        assert_eq!(e_id(339), 3_000_000_339);
    }

    #[test]
    fn encodes_form_id_with_lexeme_encoding_and_scale() {
        assert_eq!(f_id(Fid(Lid(9), 2)), 202_000_000_009);
    }

    #[test]
    fn encodes_sense_id_with_sense_offset() {
        assert_eq!(s_id(Sid(Lid(9), 2)), 212_000_000_009);
    }

    #[test]
    fn maps_supported_entity_ids() {
        assert_eq!(
            entity_id_to_u64(WikiId::EntityId(Qid(42))),
            Some(42),
            "item IDs should be supported"
        );
        assert_eq!(
            entity_id_to_u64(WikiId::PropertyId(Pid(31))),
            Some(1_000_000_031),
            "property IDs should be supported"
        );
        assert_eq!(
            entity_id_to_u64(WikiId::LexemeId(Lid(7))),
            Some(2_000_000_007),
            "lexeme IDs should be supported"
        );
    }
}
