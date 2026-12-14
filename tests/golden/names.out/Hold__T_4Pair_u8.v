// Hold::<Pair<u<8>>>  (names.wire)
`timescale 1ns / 1ns
module Hold__T_4Pair_u8 (
    // x: Pair<u<8>>
    //   [15:8] hi
    //   [7:0] lo
    input wire [15:0] x,
    // y: Pair<u<8>>
    //   [15:8] hi
    //   [7:0] lo
    output wire [15:0] y
);
    assign y = x;
endmodule
