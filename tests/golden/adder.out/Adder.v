// Adder  (adder.wire)
`timescale 1ns / 1ns
module Adder (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire [8:0] sum,
    output wire [7:0] low,
    output wire carry
);
    assign sum = {1'b0, a} + {1'b0, b};
    assign low = sum[7:0];
    assign carry = sum != {1'b0, low};
endmodule
