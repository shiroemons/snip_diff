// 移植元: fdlibm 5.3 の e_log.c（__ieee754_log）。V8 の Math.log（base/ieee754.cc）も同じ実装を使う。
//
// ====================================================
// Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//
// Developed at SunSoft, a Sun Microsystems, Inc. business.
// Permission to use, copy, modify, and distribute this
// software is freely granted, provided that this notice
// is preserved.
// ====================================================

//! 正解を作った環境（tools/diff-oracle を動かした arm64 の macOS の Node）の `Math.log` と
//! 1 ビットも違わない自然対数。
//!
//! 行の対応づけの DP は、一致した行のスコア `1 + Math.log(1 + 長さ)` を足し合わせ、浮動小数点の等号で
//! 進む向きを選ぶ。最後のビットが違うと同点の判定が変わり、Monaco と別の対応づけになりうる。
//! そこで V8 の `ieee754::log`（fdlibm）の手順を写す。
//!
//! `Math.log` の最後のビットは V8 のビルドで違う。V8 は fdlibm を clang の既定（`-ffp-contract=on`）で
//! コンパイルするので、arm64 では 1 つの式の中の「掛けて足す」が FMA 命令に融合される（x86-64 の既定の
//! ビルドでは融合されない）。ここでは正解のフィクスチャを作った arm64 の Node に合わせ、clang が融合する
//! 位置（`tryEmitFMulAdd`: 足し算・引き算の左の項が掛け算なら左を、でなければ右を融合する）だけを
//! `mul_add` にする。`mul_add` はどのプラットフォームでも 1 回の丸めなので、この関数の結果は環境によらない。
//! - 1 + n（n = 0〜100 万）で、融合しない fdlibm とは 391 個が 1 ulp 違う。
//! - Electron 46 の `Math.log` は、どちらとも違う値を返す（実装を特定できていない）。
//!
//! 違いが結果に出るのは DP で浮動小数点の和が厳密に同点になるときだけで、フィクスチャには現れない
//! （Electron で作り直したフィクスチャも、js-math.json 以外は同じだった）。
//! 一致は tests/fixtures/diff/js-math.json（100 万個の入力のハッシュ）で確かめる。

// 定数は 10 進ではなく、移植元のコメントにあるビット列で書く（10 進の桁の丸めを挟まないため）。
const LN2_HI: f64 = f64::from_bits(0x3fe6_2e42_fee0_0000);
const LN2_LO: f64 = f64::from_bits(0x3dea_39ef_3579_3c76);
const TWO54: f64 = f64::from_bits(0x4350_0000_0000_0000);
const LG1: f64 = f64::from_bits(0x3FE5_5555_5555_5593);
const LG2: f64 = f64::from_bits(0x3FD9_9999_9997_FA04);
const LG3: f64 = f64::from_bits(0x3FD2_4924_9422_9359);
const LG4: f64 = f64::from_bits(0x3FCC_71C5_1D8E_78AF);
const LG5: f64 = f64::from_bits(0x3FC7_4664_96CB_03DE);
const LG6: f64 = f64::from_bits(0x3FC3_9A09_D078_C69F);
const LG7: f64 = f64::from_bits(0x3FC2_F112_DF3E_5244);
/// 移植元の `0.33333333333333333`（1/3 に最も近い倍精度）。
const ONE_THIRD: f64 = f64::from_bits(0x3FD5_5555_5555_5555);

/// fdlibm の `__HI`。上位 32 ビットを符号付きの int として読む。
fn high_word(x: f64) -> i32 {
    // 32 ビット右へずらした値は必ず u32 に収まるので、try_from は失敗しない。
    u32::try_from(x.to_bits() >> 32)
        .unwrap_or_default()
        .cast_signed()
}

/// fdlibm の `__LO`。
fn low_word(x: f64) -> u32 {
    // 下位 32 ビットだけを残した値なので、try_from は失敗しない。
    u32::try_from(x.to_bits() & 0xffff_ffff).unwrap_or_default()
}

/// fdlibm の `__HI(x) = high`。
fn with_high_word(x: f64, high: i32) -> f64 {
    f64::from_bits((u64::from(high.cast_unsigned()) << 32) | (x.to_bits() & 0xffff_ffff))
}

/// fdlibm の `__ieee754_log`。式の形と演算の順は移植元のままにし、`mul_add` は clang が融合する位置だけに置く
/// （並べ替えたり融合の位置を変えたりすると丸めが変わる）。各行のコメントは移植元の式。
#[expect(
    clippy::many_single_char_names,
    reason = "fdlibm の変数名のまま写し、移植元と突き合わせやすくする"
)]
pub(crate) fn log(x: f64) -> f64 {
    let mut x = x;
    let mut hx = high_word(x);
    let lx = low_word(x);

    let mut k: i32 = 0;
    if hx < 0x0010_0000 {
        // x < 2**-1022
        if ((hx & 0x7fff_ffff).cast_unsigned() | lx) == 0 {
            return f64::NEG_INFINITY; // log(+-0) = -inf
        }
        if hx < 0 {
            return f64::NAN; // log(-#) = NaN
        }
        // 非正規化数は 2^54 倍して正規化する。
        k -= 54;
        x *= TWO54;
        hx = high_word(x);
    }
    if hx >= 0x7ff0_0000 {
        return x + x;
    }
    k += (hx >> 20) - 1023;
    hx &= 0x000f_ffff;
    let i = (hx + 0x95f64) & 0x0010_0000;
    x = with_high_word(x, hx | (i ^ 0x3ff0_0000)); // x か x/2 に正規化する
    k += i >> 20;
    let f = x - 1.0;
    let dk = f64::from(k);
    if (0x000f_ffff & (2 + hx)) < 3 {
        // |f| < 2**-20
        if f == 0.0 {
            // dk*ln2_hi + dk*ln2_lo
            return if k == 0 {
                0.0
            } else {
                dk.mul_add(LN2_HI, dk * LN2_LO)
            };
        }
        // f*f*(0.5 - 0.33333333333333333*f)
        let r = f * f * (-ONE_THIRD).mul_add(f, 0.5);
        // dk*ln2_hi - ((R - dk*ln2_lo) - f)
        return if k == 0 {
            f - r
        } else {
            dk.mul_add(LN2_HI, -((-dk).mul_add(LN2_LO, r) - f))
        };
    }
    let s = f / (2.0 + f);
    let z = s * s;
    let mut i = hx - 0x6147a;
    let w = z * z;
    let j = 0x6b851 - hx;
    // w*(Lg2 + w*(Lg4 + w*Lg6))
    let t1 = w * w.mul_add(w.mul_add(LG6, LG4), LG2);
    // z*(Lg1 + w*(Lg3 + w*(Lg5 + w*Lg7)))
    let t2 = z * w.mul_add(w.mul_add(w.mul_add(LG7, LG5), LG3), LG1);
    i |= j;
    let r = t2 + t1;
    if i > 0 {
        let hfsq = 0.5 * f * f;
        if k == 0 {
            // f - (hfsq - s*(hfsq + R))
            f - (-s).mul_add(hfsq + r, hfsq)
        } else {
            // dk*ln2_hi - ((hfsq - (s*(hfsq + R) + dk*ln2_lo)) - f)
            dk.mul_add(LN2_HI, -((hfsq - s.mul_add(hfsq + r, dk * LN2_LO)) - f))
        }
    } else if k == 0 {
        // f - s*(f - R)
        (-s).mul_add(f - r, f)
    } else {
        // dk*ln2_hi - ((s*(f - R) - dk*ln2_lo) - f)
        dk.mul_add(LN2_HI, -(s.mul_add(f - r, -(dk * LN2_LO)) - f))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::log;

    fn fixture() -> serde_json::Value {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/diff/js-math.json");
        serde_json::from_str(&std::fs::read_to_string(&path).expect("js-math.json を読めない"))
            .expect("js-math.json が JSON でない")
    }

    /// 正解の環境の `Math.log(1 + n)` と 1 ビットも違わないこと（tools/diff-oracle で作った値と比べる）。
    #[test]
    fn log_matches_oracle_math_log_bit_for_bit() {
        let fixture = fixture();
        for sample in fixture["logSamples"].as_array().expect("logSamples がない") {
            let n = sample[0].as_u64().expect("n が数でない");
            let expected = u64::from_str_radix(sample[1].as_str().expect("値が文字列でない"), 16)
                .expect("16 進でない");
            let n = f64::from(u32::try_from(n).expect("n が大きすぎる"));
            assert_eq!(log(1.0 + n).to_bits(), expected, "log(1 + {n})");
        }

        let limit = u32::try_from(fixture["logLimit"].as_u64().expect("logLimit がない"))
            .expect("logLimit が大きすぎる");
        let mut hash: u32 = 0x811c_9dc5;
        for n in 0..=limit {
            for byte in log(1.0 + f64::from(n)).to_le_bytes() {
                hash ^= u32::from(byte);
                hash = hash.wrapping_mul(0x0100_0193);
            }
        }
        assert_eq!(
            format!("{hash:08x}"),
            fixture["logFnv1a32"].as_str().expect("logFnv1a32 がない")
        );
    }

    #[test]
    fn log_special_values() {
        assert!(log(0.0).is_infinite() && log(0.0) < 0.0, "log(0) は -inf");
        assert!(log(-1.0).is_nan(), "log(負) は NaN");
        assert!(log(f64::INFINITY).is_infinite(), "log(inf) は inf");
        assert_eq!(log(1.0).to_bits(), 0.0_f64.to_bits(), "log(1) は +0");
        let subnormal = f64::from_bits(1);
        assert!(
            (log(subnormal) - subnormal.ln()).abs() < 1e-9,
            "非正規化数も正規化して計算する"
        );
    }
}
