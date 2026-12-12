//! 向量编解码与余弦相似度。向量以 `f32` 小端字节存进 SQLite BLOB。

/// 把向量编码为小端 `f32` 字节串。
pub fn encode(vector: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vector.len() * 4);
    for value in vector {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// 把 BLOB 解码为向量；末尾不足 4 字节的残缺数据被忽略。
pub fn decode(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

/// 余弦相似度。长度不同、空向量或零范数都返回 `0.0`。
#[allow(dead_code)] // 由 Task 3 的排序（经 rank）使用。
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut norm_a = 0.0f32;
    let mut norm_b = 0.0f32;
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    dot / (norm_a.sqrt() * norm_b.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_decode_roundtrips() {
        let vector = vec![1.0, -2.5, 0.0, 3.25];
        assert_eq!(decode(&encode(&vector)), vector);
    }

    #[test]
    fn decode_ignores_incomplete_trailing_bytes() {
        let mut bytes = encode(&[1.0, 2.0]);
        bytes.extend_from_slice(&[0xff, 0xff]);
        assert_eq!(decode(&bytes), vec![1.0, 2.0]);
    }

    #[test]
    fn cosine_handles_orthogonal_zero_and_mismatched_lengths() {
        assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0]), 1.0);
        assert_eq!(cosine(&[1.0, 0.0], &[0.0, 1.0]), 0.0);
        assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0, 0.0]), 0.0);
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 1.0]), 0.0);
        assert_eq!(cosine(&[], &[]), 0.0);
    }
}
