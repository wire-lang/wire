`timescale 1ns / 1ns
module Adder (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire [8:0] sum,
    output wire [7:0] low,
    output wire carry
);
    wire [8:0] _t5 = {1'd0, a};
    wire [8:0] _t6 = {1'd0, b};
    wire [8:0] _t7 = _t5 + _t6;
    wire [7:0] _t8 = _t7[7:0];
    wire [8:0] _t9 = {1'd0, _t8};
    assign sum = _t7;
    assign low = _t8;
    assign carry = _t7 != _t9;
endmodule
