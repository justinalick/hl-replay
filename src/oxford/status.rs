//! 54-byte order-status records (DESIGN.md 2.2, Oxford SCHEMA.md section 1).

use super::IngestError;

/// Size of one record in bytes.
pub const RECORD_LEN: usize = 54;

/// `statusId` values (Oxford `statuses.csv`).
pub mod status_id {
    /// Order accepted into the book.
    pub const OPEN: u8 = 1;
    /// Canceled by the trader.
    pub const CANCELED: u8 = 2;
    /// IOC order: the unfilled part was canceled.
    pub const IOC_CANCEL_REJECTED: u8 = 4;
    /// Filled (fully or partially).
    pub const FILLED: u8 = 5;
    /// Trigger order activated.
    pub const TRIGGERED: u8 = 9;
    /// Canceled by a scheduled (time-based) cancel.
    pub const SCHEDULED_CANCEL: u8 = 10;
    /// Statuses that never touch the book (rejections).
    pub const REJECTED: [u8; 6] = [0, 3, 6, 8, 15, 17];
}

/// `orderTypeId` values (Oxford `order_types.csv`).
pub mod order_type_id {
    /// Stop-loss market order.
    pub const STOP_MARKET: u8 = 2;
    /// Take-profit market order.
    pub const TP_MARKET: u8 = 3;
}

/// `tifId` values (Oxford `tifs.csv`).
pub mod tif_id {
    /// Add liquidity only (post-only).
    pub const ALO: u8 = 0;
    /// Good till canceled.
    pub const GTC: u8 = 1;
    /// Immediate or cancel.
    pub const IOC: u8 = 2;
}

/// One decoded record. Prices and sizes stay in the raw Oxford fixed-point
/// encoding; convert with [`crate::num::Scale`].
#[allow(missing_docs, clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusRecord {
    pub ts: u64,
    pub user_id: u32,
    pub is_builder: bool,
    pub status_id: u8,
    pub is_ask: bool,
    pub limit_px: u32,
    pub sz: u32,
    pub oid: u64,
    pub timestamp_diff_ms: u32,
    pub trigger_condition: i32,
    pub triggered: bool,
    pub is_trigger: bool,
    pub has_children: bool,
    pub is_position_tpsl: bool,
    pub reduce_only: bool,
    pub order_type_id: u8,
    pub tif_id: u8,
    pub trigger_px: u32,
    pub orig_sz: u32,
}

impl StatusRecord {
    /// Decode one little-endian record.
    pub fn decode(b: &[u8; RECORD_LEN]) -> Self {
        let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"));
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"));
        let i32_at = |o: usize| i32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"));
        Self {
            ts: u64_at(0),
            user_id: u32_at(8),
            is_builder: b[12] != 0,
            status_id: b[13],
            is_ask: b[14] != 0,
            limit_px: u32_at(15),
            sz: u32_at(19),
            oid: u64_at(23),
            timestamp_diff_ms: u32_at(31),
            trigger_condition: i32_at(35),
            triggered: b[39] != 0,
            is_trigger: b[40] != 0,
            has_children: b[41] != 0,
            is_position_tpsl: b[42] != 0,
            reduce_only: b[43] != 0,
            order_type_id: b[44],
            tif_id: b[45],
            trigger_px: u32_at(46),
            orig_sz: u32_at(50),
        }
    }

    /// True for a status that ends the order's life on the book: any status
    /// other than open, triggered, a rejection, or a partial `filled`.
    pub fn is_terminal(&self) -> bool {
        match self.status_id {
            status_id::OPEN | status_id::TRIGGERED => false,
            status_id::FILLED => self.sz.trailing_zeros() >= 29, // 29-bit mantissa is zero
            s => !status_id::REJECTED.contains(&s),
        }
    }
}

/// Decode a concatenation of records, checking the length and `ts` order.
///
/// # Errors
///
/// Returns [`IngestError`] if the length is not a multiple of the record size or `ts`
/// goes backwards.
pub fn parse_statuses(bytes: &[u8]) -> Result<Vec<StatusRecord>, IngestError> {
    if !bytes.len().is_multiple_of(RECORD_LEN) {
        return Err(IngestError::Record {
            index: bytes.len() / RECORD_LEN,
            msg: format!(
                "trailing {} bytes; length is not a multiple of {RECORD_LEN}",
                bytes.len() % RECORD_LEN
            ),
        });
    }
    let mut out = Vec::with_capacity(bytes.len() / RECORD_LEN);
    let mut prev = 0;
    for (index, chunk) in bytes.chunks_exact(RECORD_LEN).enumerate() {
        let r = StatusRecord::decode(chunk.try_into().expect("exact chunk"));
        if r.ts < prev {
            return Err(IngestError::Record {
                index,
                msg: format!("ts {} is before previous {prev}", r.ts),
            });
        }
        prev = r.ts;
        out.push(r);
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::decimal_bitwise_operands)]
mod tests {
    use super::*;

    #[test]
    fn decodes_field_offsets() {
        let mut b = [0u8; RECORD_LEN];
        b[0..8].copy_from_slice(&7u64.to_le_bytes());
        b[13] = status_id::CANCELED;
        b[14] = 1;
        b[15..19].copy_from_slice(&((1u32 << 29) | 902_700).to_le_bytes());
        b[23..31].copy_from_slice(&253_901_792_622u64.to_le_bytes());
        b[45] = tif_id::ALO;
        b[50..54].copy_from_slice(&((5u32 << 29) | 44).to_le_bytes());
        let r = StatusRecord::decode(&b);
        assert_eq!(
            (r.ts, r.status_id, r.is_ask, r.oid, r.tif_id),
            (7, 2, true, 253_901_792_622, 0)
        );
        assert_eq!(r.limit_px, (1 << 29) | 902_700);
        assert_eq!(r.orig_sz, (5 << 29) | 44);
        assert!(r.is_terminal());
    }

    #[test]
    fn every_field_has_its_own_bytes() {
        // Byte i holds i + 1, so each field reads back the bytes at its offset.
        let mut b = [0u8; RECORD_LEN];
        for (byte, value) in b.iter_mut().zip(1u8..) {
            *byte = value;
        }
        let want = StatusRecord {
            ts: u64::from_le_bytes([1, 2, 3, 4, 5, 6, 7, 8]),
            user_id: u32::from_le_bytes([9, 10, 11, 12]),
            is_builder: true,
            status_id: 14,
            is_ask: true,
            limit_px: u32::from_le_bytes([16, 17, 18, 19]),
            sz: u32::from_le_bytes([20, 21, 22, 23]),
            oid: u64::from_le_bytes([24, 25, 26, 27, 28, 29, 30, 31]),
            timestamp_diff_ms: u32::from_le_bytes([32, 33, 34, 35]),
            trigger_condition: i32::from_le_bytes([36, 37, 38, 39]),
            triggered: true,
            is_trigger: true,
            has_children: true,
            is_position_tpsl: true,
            reduce_only: true,
            order_type_id: 45,
            tif_id: 46,
            trigger_px: u32::from_le_bytes([47, 48, 49, 50]),
            orig_sz: u32::from_le_bytes([51, 52, 53, 54]),
        };
        assert_eq!(StatusRecord::decode(&b), want);
    }

    #[test]
    fn each_flag_reads_one_byte() {
        let flags = |r: &StatusRecord| {
            [
                r.is_builder,
                r.is_ask,
                r.triggered,
                r.is_trigger,
                r.has_children,
                r.is_position_tpsl,
                r.reduce_only,
            ]
        };
        let zero = [0u8; RECORD_LEN];
        assert_eq!(flags(&StatusRecord::decode(&zero)), [false; 7]);
        for (flag, offset) in [12, 14, 39, 40, 41, 42, 43].into_iter().enumerate() {
            let mut b = zero;
            b[offset] = 1;
            let mut want = [false; 7];
            want[flag] = true;
            assert_eq!(flags(&StatusRecord::decode(&b)), want, "byte {offset}");
        }
    }

    #[test]
    fn rejects_bad_length_and_order() {
        assert!(parse_statuses(&[0u8; 55]).is_err());
        let err = parse_statuses(&[0u8; 2 * RECORD_LEN + 1]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "record 2: trailing 1 bytes; length is not a multiple of 54"
        );

        let mut two = [0u8; 2 * RECORD_LEN];
        two[0..8].copy_from_slice(&5u64.to_le_bytes());
        two[RECORD_LEN..RECORD_LEN + 8].copy_from_slice(&4u64.to_le_bytes());
        let err = parse_statuses(&two).unwrap_err();
        assert_eq!(err.to_string(), "record 1: ts 4 is before previous 5");
    }
}
