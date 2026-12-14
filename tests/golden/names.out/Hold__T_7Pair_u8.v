// Hold::<Pair_u8>  (names.wire)
`timescale 1ns / 1ns
module Hold__T_7Pair_u8 (
    // x: Pair_u8
    //   [15:8] hi
    //   [7:0] lo
    input wire [15:0] x,
    // y: Pair_u8
    //   [15:8] hi
    //   [7:0] lo
    output wire [15:0] y
);
    assign y = x;
endmodule
