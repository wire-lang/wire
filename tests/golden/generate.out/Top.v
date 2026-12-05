`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] d,
    output wire [7:0] shifted,
    output wire [7:0] chained,
    output wire [7:0] ones,
    output wire odd,
    output wire [23:0] spread
);
    wire [7:0] _t7;
    wire [7:0] _t1 = _t7;
    wire [7:0] _t9;
    wire [7:0] _t2 = _t9;
    wire [7:0] _t10 = d;
    wire [7:0] _t11;
    wire [7:0] _t3 = _t11;
    wire [7:0] _t12 = d;
    wire _t13;
    wire _t4 = _t13;
    wire [7:0] _t14 = d;
    wire [23:0] _t15;
    wire [23:0] _t5 = _t15;
    wire [7:0] _t6 = d;
    wire [7:0] _t8 = d;
    Shift__N_3 _i0 (.clk(clk), .rst(rst), .d(_t6), .q(_t7));
    Chain__N_2 _i1 (.clk(clk), .rst(rst), .d(_t8), .q(_t9));
    Pop__N_8 _i2 (.a(_t10), .count(_t11));
    Parity__N_8 _i3 (.a(_t12), .odd(_t13));
    Spread__N_3 _i4 (.a(_t14), .y(_t15));
    assign shifted = _t1;
    assign chained = _t2;
    assign ones = _t3;
    assign odd = _t4;
    assign spread = _t5;
endmodule
