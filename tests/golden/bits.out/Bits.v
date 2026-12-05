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
    wire _t9 = word[7];
    wire _t3 = _t9;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [7:0] _t10 = word >> sel;
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t11 = _t10[0];
    wire _t4 = _t11;
    wire [3:0] _t12 = word[7:4];
    wire [3:0] _t5 = _t12;
    wire [3:0] _t13 = word[3:0];
    wire [3:0] _t14 = word[7:4];
    wire [7:0] _t15 = {_t13, _t14};
    wire [7:0] _t6 = _t15;
    wire [1:0] _t16 = 2'd2;
    wire [7:0] _t17 = word << _t16;
    wire [7:0] _t7 = _t17;
    wire _t18 = 1'd1;
    wire [7:0] _t19 = $unsigned($signed(_t2) >>> _t18);
    wire [7:0] _t8 = _t19;
    assign top = _t3;
    assign picked = _t4;
    assign nibble = _t5;
    assign swapped = _t6;
    assign scaled = _t7;
    assign halved = $signed(_t8);
endmodule
