`timescale 1ns / 1ns
module Adder (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire [8:0] sum,
    output wire [7:0] low,
    output wire carry
);
    wire [8:0] _t7 = {1'b0, a} + {1'b0, b};
    wire [7:0] _t8 = _t7[7:0];
    assign sum = _t7;
    assign low = _t8;
    assign carry = _t7 != {1'b0, _t8};
endmodule
