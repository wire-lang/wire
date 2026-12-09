// Mask  (mask.wire)
`timescale 1ns / 1ns
module Mask (
    input wire [3:0] a,
    input wire [3:0] b,
    output wire [3:0] y
);
    wire [3:0] sum = a + b;
    wire [3:0] mask = 4'ha;
    assign y = sum ^ mask;
endmodule
