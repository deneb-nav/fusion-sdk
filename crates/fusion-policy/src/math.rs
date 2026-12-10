//! Overflow-safe `a * b / d` for pip amounts (u128 × u128 needs 256 bits).

/// `floor(a * b / d)`; `None` if `d == 0` or the result does not fit into u128.
pub fn mul_div(a: u128, b: u128, d: u128) -> Option<u128> {
    if d == 0 {
        return None;
    }
    if let Some(p) = a.checked_mul(b) {
        return Some(p / d);
    }
    // 256-bit product as (hi, lo), then binary long division by d.
    let (hi, lo) = mul_wide(a, b);
    if hi >= d {
        return None; // quotient ≥ 2^128
    }
    let mut rem: u128 = hi;
    let mut q: u128 = 0;
    for i in (0..128).rev() {
        let carry = rem >> 127;
        rem = (rem << 1) | ((lo >> i) & 1);
        q <<= 1;
        if carry == 1 || rem >= d {
            rem = rem.wrapping_sub(d);
            q |= 1;
        }
    }
    Some(q)
}

fn mul_wide(a: u128, b: u128) -> (u128, u128) {
    const M: u128 = u64::MAX as u128;
    let (a1, a0) = (a >> 64, a & M);
    let (b1, b0) = (b >> 64, b & M);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 64) + (p01 & M) + (p10 & M);
    let lo = (p00 & M) | (mid << 64);
    let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
    (hi, lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_and_wide() {
        assert_eq!(mul_div(10, 20, 3), Some(66));
        assert_eq!(mul_div(1, 1, 0), None);
        // 2^127 * 4 / 8 = 2^126: product overflows u128, result fits
        assert_eq!(mul_div(1u128 << 127, 4, 8), Some(1u128 << 126));
        // u128::MAX * u128::MAX / u128::MAX = u128::MAX
        assert_eq!(mul_div(u128::MAX, u128::MAX, u128::MAX), Some(u128::MAX));
        // result too large
        assert_eq!(mul_div(u128::MAX, 2, 1), None);
        // pip example: 1000 BIP at 1.3e22 pip out per coin in
        let bip = 1_000_000_000_000_000_000u128;
        assert_eq!(
            mul_div(1_000 * bip, 13_000 * bip, bip),
            Some(13_000_000 * bip)
        );
    }
}
