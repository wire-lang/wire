`timescale 1ns / 1ns
module Mask (
    input wire [3:0] a,
    input wire [3:0] b,
    output wire [3:0] y
);
    wire [3:0] _t3 = a + b;
    wire [3:0] sum = _t3;
    wire [3:0] _t6 = 4'd10;
    wire [3:0] mask = _t6;
    wire [3:0] _t7 = sum ^ mask;
    wire [3:0] _t2 = _t7;
    assign y = _t2;
endmodule
