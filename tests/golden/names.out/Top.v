// Top  (names.wire)
`timescale 1ns / 1ns
module Top (
    input wire [7:0] a,
    input wire [7:0] b,
    // p: Pair<u<8>>
    //   [15:8] hi
    //   [7:0] lo
    output wire [15:0] p,
    // q: Pair_u8
    //   [15:8] hi
    //   [7:0] lo
    output wire [15:0] q
);
    wire [15:0] Hold_0_t0 = {a, b};
    wire [15:0] Hold_0_y;
    Hold__T_4Pair_u8 Hold_0 (.x(Hold_0_t0), .y(Hold_0_y));
    wire [15:0] Hold_1_t0 = {b, a};
    wire [15:0] Hold_1_y;
    Hold__T_7Pair_u8 Hold_1 (.x(Hold_1_t0), .y(Hold_1_y));
    assign p = Hold_0_y;
    assign q = Hold_1_y;
endmodule
