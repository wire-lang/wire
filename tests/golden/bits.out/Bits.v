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
    /* verilator lint_off UNUSEDSIGNAL */
    wire [7:0] _t10 = word >> sel;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] _t13 = word[3:0];
    wire [3:0] _t14 = word[7:4];
    wire [7:0] _t19 = $unsigned($signed(_t2) >>> 1'd1);
    assign top = word[7];
    assign picked = _t10[0];
    assign nibble = word[7:4];
    assign swapped = {_t13, _t14};
    assign scaled = word << 2'd2;
    assign halved = $signed(_t19);
endmodule
