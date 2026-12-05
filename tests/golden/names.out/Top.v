`timescale 1ns / 1ns
module Top (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire [15:0] p,
    output wire [15:0] q
);
    wire [15:0] _t4 = {a, b};
    wire [15:0] _t5 = _t4;
    wire [15:0] _t6;
    wire [15:0] _t2 = _t6;
    wire [15:0] _t7 = {b, a};
    wire [15:0] _t8 = _t7;
    wire [15:0] _t9;
    wire [15:0] _t3 = _t9;
    Hold__T_4Pair_u8 _i0 (.x(_t5), .y(_t6));
    Hold__T_7Pair_u8 _i1 (.x(_t8), .y(_t9));
    assign p = _t2;
    assign q = _t3;
endmodule
