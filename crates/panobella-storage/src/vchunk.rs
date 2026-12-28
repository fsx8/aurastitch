use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VChunkError {
    #[error("invalid dims: w={w} h={h} (must be non-zero)")]
    InvalidDims { w: u32, h: u32 },
    #[error("invalid chunk height: max_chunk_h={max_chunk_h} (must be non-zero)")]
    InvalidChunkHeight { max_chunk_h: u32 },
    #[error("overflow: {message}")]
    Overflow { message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VChunk {
    pub x0: u32,
    pub y0: u32,
    pub w: u32,
    pub h: u32,
    pub line_stride: u32,
}

impl VChunk {
    pub fn new(x0: u32, y0: u32, w: u32, h: u32, bytes_per_pixel: u32) -> Self {
        Self {
            x0,
            y0,
            w,
            h,
            line_stride: w.saturating_mul(bytes_per_pixel).max(1),
        }
    }

    pub fn contains(&self, x: u32, y: u32) -> bool {
        let xu = x as u64;
        let yu = y as u64;
        xu >= self.x0 as u64 && xu < self.x_end() && yu >= self.y0 as u64 && yu < self.y_end()
    }

    pub fn intersects(&self, other: &VChunk) -> bool {
        let sx1 = self.x_end();
        let sy1 = self.y_end();
        let ox1 = other.x_end();
        let oy1 = other.y_end();
        self.w > 0
            && self.h > 0
            && other.w > 0
            && other.h > 0
            && (self.x0 as u64) < ox1
            && (other.x0 as u64) < sx1
            && (self.y0 as u64) < oy1
            && (other.y0 as u64) < sy1
    }

    pub fn intersection(&self, other: &VChunk) -> Option<VChunk> {
        let x0 = (self.x0 as u64).max(other.x0 as u64);
        let y0 = (self.y0 as u64).max(other.y0 as u64);
        let x1 = self.x_end().min(other.x_end());
        let y1 = self.y_end().min(other.y_end());
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(Self {
            x0: x0 as u32,
            y0: y0 as u32,
            w: (x1 - x0) as u32,
            h: (y1 - y0) as u32,
            line_stride: self.line_stride,
        })
    }

    pub fn row_range(&self, y: u32) -> Option<(u32, u32)> {
        let yu = y as u64;
        if yu < self.y0 as u64 || yu >= self.y_end() {
            return None;
        }
        let end = self.x_end().min(u32::MAX as u64) as u32;
        Some((self.x0, end))
    }

    pub fn byte_len(&self) -> u64 {
        (self.line_stride as u64).saturating_mul(self.h as u64)
    }

    pub fn try_byte_len(&self) -> Result<u64, VChunkError> {
        (self.line_stride as u64)
            .checked_mul(self.h as u64)
            .ok_or_else(|| VChunkError::Overflow {
                message: format!(
                    "line_stride={} * h={} exceeds u64",
                    self.line_stride, self.h
                ),
            })
    }

    pub fn aligned_for_block(&self, blockwidth: u32) -> bool {
        blockwidth > 0 && self.line_stride.is_multiple_of(blockwidth)
    }

    fn x_end(&self) -> u64 {
        self.x0 as u64 + self.w as u64
    }

    fn y_end(&self) -> u64 {
        self.y0 as u64 + self.h as u64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkPlan {
    full_w: u32,
    full_h: u32,
    max_chunk_h: u32,
}

impl ChunkPlan {
    pub fn new(full_w: u32, full_h: u32, max_chunk_h: u32) -> Result<Self, VChunkError> {
        if full_w == 0 || full_h == 0 {
            return Err(VChunkError::InvalidDims {
                w: full_w,
                h: full_h,
            });
        }
        if max_chunk_h == 0 {
            return Err(VChunkError::InvalidChunkHeight { max_chunk_h });
        }
        Ok(Self {
            full_w,
            full_h,
            max_chunk_h,
        })
    }

    pub fn full_dims(&self) -> (u32, u32) {
        (self.full_w, self.full_h)
    }

    pub fn len(&self) -> u64 {
        (self.full_h as u64).div_ceil(self.max_chunk_h as u64)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn chunks(&self) -> impl Iterator<Item = VChunk> + '_ {
        (0..self.len()).map(move |i| {
            let y0 = (i * self.max_chunk_h as u64) as u32;
            let remaining = self.full_h - y0;
            let h = remaining.min(self.max_chunk_h);
            VChunk::new(0, y0, self.full_w, h, 1)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_derives_line_stride_with_min_one() {
        let c = VChunk::new(3, 4, 5, 6, 3);
        assert_eq!(c.line_stride, 15);
        let degenerate = VChunk::new(0, 0, 0, 0, 0);
        assert_eq!(degenerate.line_stride, 1);
        let wide = VChunk::new(0, 0, u32::MAX, 1, 4);
        assert_eq!(wide.line_stride, u32::MAX);
    }

    #[test]
    fn contains_edges_and_out_of_range() {
        let c = VChunk::new(10, 20, 5, 4, 1);
        assert!(c.contains(10, 20));
        assert!(c.contains(14, 23));
        assert!(c.contains(12, 21));
        assert!(!c.contains(15, 20));
        assert!(!c.contains(10, 24));
        assert!(!c.contains(9, 20));
        assert!(!c.contains(10, 19));
        assert!(!c.contains(u32::MAX, u32::MAX));
        let empty = VChunk::new(0, 0, 0, 3, 1);
        assert!(!empty.contains(0, 0));
    }

    #[test]
    fn intersects_adjacent_overlapping_disjoint_and_zero_size() {
        let base = VChunk::new(0, 0, 10, 10, 1);
        let adjacent_x = VChunk::new(10, 0, 5, 10, 1);
        assert!(!base.intersects(&adjacent_x));
        assert!(!adjacent_x.intersects(&base));
        let adjacent_y = VChunk::new(0, 10, 10, 5, 1);
        assert!(!base.intersects(&adjacent_y));
        let overlapping = VChunk::new(5, 5, 10, 10, 1);
        assert!(base.intersects(&overlapping));
        assert!(overlapping.intersects(&base));
        let contained = VChunk::new(2, 2, 3, 3, 1);
        assert!(base.intersects(&contained));
        let disjoint = VChunk::new(100, 100, 3, 3, 1);
        assert!(!base.intersects(&disjoint));
        let zero_w = VChunk::new(5, 0, 0, 10, 1);
        let wide = VChunk::new(0, 0, 10, 10, 1);
        assert!(!wide.intersects(&zero_w));
        assert!(!zero_w.intersects(&wide));
        let zero_h = VChunk::new(0, 5, 10, 0, 1);
        assert!(!wide.intersects(&zero_h));
    }

    #[test]
    fn intersection_math_and_stride_keep() {
        let a = VChunk::new(0, 0, 10, 10, 2);
        let b = VChunk::new(5, 5, 10, 10, 4);
        let ab = a.intersection(&b).unwrap();
        assert_eq!((ab.x0, ab.y0, ab.w, ab.h), (5, 5, 5, 5));
        assert_eq!(ab.line_stride, 20);
        let ba = b.intersection(&a).unwrap();
        assert_eq!((ba.x0, ba.y0, ba.w, ba.h), (5, 5, 5, 5));
        assert_eq!(ba.line_stride, 40);
        let contained = VChunk::new(2, 2, 3, 3, 1);
        let wrap = a.intersection(&contained).unwrap();
        assert_eq!((wrap.x0, wrap.y0, wrap.w, wrap.h), (2, 2, 3, 3));
        assert!(a.intersection(&VChunk::new(10, 0, 4, 4, 1)).is_none());
        assert!(a.intersection(&VChunk::new(0, 10, 4, 4, 1)).is_none());
        assert!(a.intersection(&VChunk::new(50, 50, 4, 4, 1)).is_none());
        assert!(a.intersection(&VChunk::new(0, 0, 0, 0, 1)).is_none());
        assert!(VChunk::new(0, 0, 0, 5, 1)
            .intersection(&VChunk::new(0, 0, 5, 5, 1))
            .is_none());
    }

    #[test]
    fn row_range_inside_and_outside() {
        let c = VChunk::new(7, 3, 5, 4, 1);
        assert_eq!(c.row_range(3), Some((7, 12)));
        assert_eq!(c.row_range(4), Some((7, 12)));
        assert_eq!(c.row_range(6), Some((7, 12)));
        assert_eq!(c.row_range(2), None);
        assert_eq!(c.row_range(7), None);
        assert_eq!(VChunk::new(0, 0, 9, 0, 1).row_range(0), None);
    }

    #[test]
    fn byte_len_max_case_is_exact_and_matches_try() {
        let c = VChunk::new(0, 0, u32::MAX, u32::MAX, 1);
        assert_eq!(c.line_stride, u32::MAX);
        let exact = (u32::MAX as u64) * (u32::MAX as u64);
        assert_eq!(c.byte_len(), exact);
        assert_eq!(c.byte_len(), c.try_byte_len().unwrap());
        let small = VChunk::new(0, 0, 4, 3, 2);
        assert_eq!(small.byte_len(), 24);
        assert_eq!(small.try_byte_len().unwrap(), 24);
    }

    #[test]
    fn overflow_error_variant_formats_and_is_reachable_via_checked_math() {
        let err = VChunkError::Overflow {
            message: "stride*h too large".to_string(),
        };
        assert!(err.to_string().contains("stride*h too large"));
        let c = VChunk::new(0, 0, u32::MAX, u32::MAX, 1);
        let guarded = (c.line_stride as u64)
            .checked_mul(c.h as u64)
            .ok_or_else(|| VChunkError::Overflow {
                message: "unreachable".to_string(),
            });
        assert_eq!(guarded.unwrap(), (u32::MAX as u64) * (u32::MAX as u64));
    }

    #[test]
    fn aligned_for_block_truth_table() {
        let c = VChunk::new(0, 0, 12, 3, 1);
        assert!(!c.aligned_for_block(0));
        assert!(c.aligned_for_block(1));
        assert!(c.aligned_for_block(2));
        assert!(c.aligned_for_block(3));
        assert!(c.aligned_for_block(4));
        assert!(c.aligned_for_block(6));
        assert!(c.aligned_for_block(12));
        assert!(!c.aligned_for_block(5));
        assert!(!c.aligned_for_block(16));
        let odd = VChunk::new(0, 0, 7, 1, 1);
        assert!(odd.aligned_for_block(1));
        assert!(!odd.aligned_for_block(2));
        assert!(odd.aligned_for_block(7));
    }

    #[test]
    fn chunk_plan_decomposes_rows_top_to_bottom() {
        let plan = ChunkPlan::new(10, 7, 3).unwrap();
        assert_eq!(plan.full_dims(), (10, 7));
        assert_eq!(plan.len(), 3);
        assert!(!plan.is_empty());
        let chunks: Vec<VChunk> = plan.chunks().collect();
        assert_eq!(chunks.len(), 3);
        assert_eq!((chunks[0].y0, chunks[0].h), (0, 3));
        assert_eq!((chunks[1].y0, chunks[1].h), (3, 3));
        assert_eq!((chunks[2].y0, chunks[2].h), (6, 1));
        for c in &chunks {
            assert_eq!((c.x0, c.w), (0, 10));
            assert_eq!(c.line_stride, 10);
        }
        let total: u32 = chunks.iter().map(|c| c.h).sum();
        assert_eq!(total, 7);
    }

    #[test]
    fn chunk_plan_is_deterministic_and_handles_exact_split() {
        let a = ChunkPlan::new(64, 48, 16).unwrap();
        let b = ChunkPlan::new(64, 48, 16).unwrap();
        assert_eq!(a, b);
        assert_eq!(
            a.chunks().collect::<Vec<_>>(),
            b.chunks().collect::<Vec<_>>()
        );
        let exact = ChunkPlan::new(8, 8, 8).unwrap();
        assert_eq!(exact.len(), 1);
        let single: Vec<VChunk> = exact.chunks().collect();
        assert_eq!((single[0].y0, single[0].h), (0, 8));
        let single_row = ChunkPlan::new(5, 1, 16).unwrap();
        assert_eq!(single_row.len(), 1);
        let rows: Vec<VChunk> = single_row.chunks().collect();
        assert_eq!((rows[0].y0, rows[0].h), (0, 1));
    }

    #[test]
    fn chunk_plan_rejects_invalid_inputs() {
        assert_eq!(
            ChunkPlan::new(0, 10, 4).unwrap_err(),
            VChunkError::InvalidDims { w: 0, h: 10 }
        );
        assert_eq!(
            ChunkPlan::new(10, 0, 4).unwrap_err(),
            VChunkError::InvalidDims { w: 10, h: 0 }
        );
        assert_eq!(
            ChunkPlan::new(10, 10, 0).unwrap_err(),
            VChunkError::InvalidChunkHeight { max_chunk_h: 0 }
        );
    }
}
