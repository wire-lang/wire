//! What hover says of built-in methods and types.

/// The form of built-in `method` and what it gives.
pub fn method(method: &str) -> (&'static str, &'static str) {
    match method {
        "trunc" => (
            "x.trunc::<M>()",
            "The low M bits of `x`: a `u<M>` from a `u`, an `s<M>` from an `s`. Left out, M is inferred from the expected type.",
        ),
        "sign_extend" => (
            "x.sign_extend::<M>()",
            "`x`, a `u<N>`, as a `u<M>` whose new bits each copy the top bit of `x`. Left out, M is inferred from the expected type.",
        ),
        "bits" => ("x.bits()", "The layout of `x` as a `u<width>`."),
        "signed" => ("x.signed()", "The bits of `x`, a `u<N>`, as an `s<N>`."),
        "reinterpret" => (
            "x.reinterpret::<T>()",
            "The `T` whose layout is `x`, a `u<width(T)>`, as `T::from_bits(x)` gives it. Poison on an invalid encoding. Left out, T is inferred from the expected type.",
        ),
        "from_bits" => (
            "T::from_bits(x)",
            "The `T` whose layout is `x`, a `u<width(T)>`. Poison on an invalid encoding.",
        ),
        "to_index" => (
            "x.to_index::<N>()",
            "`x`, a `u`, as an `Index<N>`. Poison if it is N or more. Left out, N is inferred from the expected type.",
        ),
        "sat_add" => (
            "x.sat_add(y)",
            "`x + y` in the type of both, clamped to the type's bounds.",
        ),
        "sat_sub" => (
            "x.sat_sub(y)",
            "`x - y` in the type of both, clamped to the type's bounds.",
        ),
        "sat_mul" => (
            "x.sat_mul(y)",
            "`x * y` in the type of both, clamped to the type's bounds.",
        ),
        "any" => ("x.any()", "Whether any bit of `x` is set: a `bool`."),
        "all" => ("x.all()", "Whether every bit of `x` is set: a `bool`."),
        "parity" => ("x.parity()", "The XOR of every bit of `x`: a `bool`."),
        "reverse" => (
            "x.reverse()",
            "`x` with its bits in reverse order, in the same type.",
        ),
        "read" => (
            "mem.read(addr)",
            "A read port of memory `mem`: the word at `addr`.",
        ),
        "write" => (
            "mem.write(addr, data)\nmem.write(addr, data, mask)",
            "A write port of memory `mem`: writes `data` at `addr`. With `mask`, a `[bool; K]`, it writes element `i` of the word only where `mask[i]` holds.",
        ),
        "len" => (
            "x.len()",
            "The length of a compile-time array, string or array constant: a `uint`. A string's length counts its bytes in UTF-8.",
        ),
        "next" => (
            "r.next",
            "The value register `r` loads at the next active edge where its reset is not asserted.",
        ),
        "has_reset" => (
            "D.has_reset",
            "Whether domain `D` has a reset: a compile-time `bool`.",
        ),
        "async_reset" => (
            "D.async_reset",
            "Whether domain `D`'s reset is `async`: a compile-time `bool`, `false` for a domain without a reset.",
        ),
        "in_reset" => (
            "D.in_reset",
            "Whether domain `D`'s reset is asserted, whatever its polarity: a hardware `bool` in `D`, and the constant `false` for a domain without a reset. A memory write under `if !D.in_reset` does not happen in reset.",
        ),
        _ => ("", ""),
    }
}

/// The form of built-in type `ty` and what its values are.
pub fn ty(ty: &str) -> (&'static str, &'static str) {
    match ty {
        "bool" => (
            "bool",
            "`false` or `true`, 1 bit. Both a hardware and a compile-time type.",
        ),
        "u" => ("u<N>", "An unsigned integer of N bits, N ≥ 1: 0 … 2^N - 1."),
        "s" => (
            "s<N>",
            "A signed integer of N bits in two's complement, N ≥ 1: -2^(N-1) … 2^(N-1) - 1.",
        ),
        "Index" => (
            "Index<N>",
            "An index below N, N ≥ 2, in ⌈log2 N⌉ bits: 0 … N - 1.",
        ),
        "uint" => ("uint", "A compile-time integer of any size, at least 0."),
        "int" => ("int", "A compile-time integer of any size."),
        "str" => ("str", "A compile-time string."),
        "clock" => (
            "clock",
            "A clock signal, 1 bit: the type of an extern module's clock ports.",
        ),
        "reset" => (
            "reset",
            "A reset signal, 1 bit: the type of an extern module's reset ports and of a module output that drives a reset.",
        ),
        _ => ("", ""),
    }
}
