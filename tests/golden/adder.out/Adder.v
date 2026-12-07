`timescale 1ns / 1ns
module Adder (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire [8:0] sum,
    output wire [7:0] low,
    output wire carry
);
    wire [8:0] sum_t0 = {1'b0, a} + {1'b0, b};
    wire [7:0] low_t0 = sum_t0[7:0];
    assign sum = sum_t0;
    assign low = low_t0;
    assign carry = sum_t0 != {1'b0, low_t0};
endmodule
