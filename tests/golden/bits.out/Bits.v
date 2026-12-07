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
    wire [7:0] _t2 = $unsigned(sample);
    wire [3:0] _t12 = word[7:4];
    assign top = word[7];
    assign picked = word[sel];
    assign nibble = _t12;
    assign swapped = {word[3:0], _t12};
    assign scaled = word << 2;
    assign halved = $signed($unsigned($signed(_t2) >>> 1));
endmodule
