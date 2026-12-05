`timescale 1ns / 1ns
module Delta (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire signed [8:0] diff,
    output wire a_bigger,
    output wire signed [8:0] clamped
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    wire [8:0] _t5 = {1'd0, a};
    wire [8:0] _t6 = {1'd0, b};
    wire [8:0] _t7 = _t5 - _t6;
    wire [8:0] _t2 = _t7;
    wire [8:0] _t8 = 9'd0;
    wire _t9 = $signed(_t8) < $signed(_t2);
    wire _t3 = _t9;
    wire [8:0] _t10 = 9'd412;
    wire _t11 = $signed(_t2) < $signed(_t10);
    wire [8:0] _t12 = 9'd412;
    wire [8:0] _t13 = _t11 ? _t12 : _t2;
    wire [8:0] _t4 = _t13;
    assign diff = $signed(_t2);
    assign a_bigger = _t3;
    assign clamped = $signed(_t4);
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
