`timescale 1ns / 1ns
module Spread__N_3 (
    input wire [7:0] a,
    output wire [23:0] y
);
    wire [7:0] _t11 = 8'd2;
    wire [7:0] _t12 = a + _t11;
    wire [7:0] _t4 = _t12;
    wire [7:0] _t9 = 8'd1;
    wire [7:0] _t10 = a + _t9;
    wire [7:0] _t3 = _t10;
    wire [7:0] _t7 = 8'd0;
    wire [7:0] _t8 = a + _t7;
    wire [7:0] _t2 = _t8;
    wire [15:0] _t5 = {_t3, _t2};
    wire [23:0] _t6 = {_t4, _t5};
    wire [23:0] _t1 = _t6;
    assign y = _t1;
endmodule
