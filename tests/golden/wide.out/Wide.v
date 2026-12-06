`timescale 1ns / 1ns
module Wide (
    input wire [63:0] a,
    input wire [63:0] b,
    output wire [64:0] sum,
    output wire [127:0] product,
    output wire top
);
    wire [64:0] _t5 = {1'b0, a};
    wire [64:0] _t6 = {1'b0, b};
    wire [127:0] _t8 = {64'd0, a};
    wire [127:0] _t9 = {64'd0, b};
    wire [127:0] _t10 = _t8 * _t9;
    assign sum = _t5 + _t6;
    assign product = _t10;
    assign top = _t10[127];
endmodule
