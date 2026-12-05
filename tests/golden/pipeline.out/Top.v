`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] a,
    input wire [7:0] b,
    input wire signed [3:0] c,
    output wire [16:0] sum,
    output wire neg,
    output wire [7:0] d
);
    wire [3:0] _t2 = $unsigned(c);
    wire [17:0] _t9;
    wire [17:0] s = _t9;
    wire [16:0] _t11 = s[17:1];
    wire [16:0] _t3 = _t11;
    wire _t12 = s[0];
    wire _t4 = _t12;
    wire [7:0] _t14;
    wire [7:0] _t5 = _t14;
    wire [7:0] _t6 = a;
    wire [7:0] _t7 = b;
    wire [3:0] _t8 = _t2;
    wire [7:0] _t13 = a;
    wire signed [3:0] _i0_1_c = $signed(_t8);
    mul_add _i0_1 (.clk(clk), .rst(rst), .a(_t6), .b(_t7), .c(_i0_1_c), .out(_t9));
    delay__N_2 _i1 (.clk(clk), .rst(rst), .x(_t13), .out(_t14));
    assign sum = _t3;
    assign neg = _t4;
    assign d = _t5;
endmodule
