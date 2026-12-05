`timescale 1ns / 1ns
module Wide (
    input wire [63:0] a,
    input wire [63:0] b,
    output wire [64:0] sum,
    output wire [127:0] product,
    output wire top
);
    wire [64:0] _t5 = {1'd0, a};
    wire [64:0] _t6 = {1'd0, b};
    wire [64:0] _t7 = _t5 + _t6;
    wire [64:0] _t2 = _t7;
    wire [127:0] _t8 = {64'd0, a};
    wire [127:0] _t9 = {64'd0, b};
    wire [127:0] _t10 = _t8 * _t9;
    wire [127:0] _t3 = _t10;
    wire _t11 = _t3[127];
    wire _t4 = _t11;
    assign sum = _t2;
    assign product = _t3;
    assign top = _t4;
endmodule
