// Bits  (bits.wire)
`timescale 1ns / 1ns
module Bits (
    input wire [7:0] word,
    input wire [2:0] sel,
    input wire signed [7:0] sample,
    output wire top,
    output wire picked,
    output wire [3:0] nibble,
    output wire [7:0] swapped,
    output wire [7:0] scaled,
    output wire signed [7:0] halved
);
    wire [7:0] sample_u = $unsigned(sample);
    assign top = word[7];
    assign picked = word[sel];
    assign nibble = word[7:4];
    assign swapped = {word[3:0], nibble};
    assign scaled = word << 2;
    assign halved = $signed($unsigned($signed(sample_u) >>> 1));
endmodule
