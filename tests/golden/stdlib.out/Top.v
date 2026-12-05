`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    input wire start,
    output wire [9:0] sum,
    output wire started
);
    wire [7:0] _t4 = x;
    wire [9:0] _t5;
    wire [9:0] _t2 = _t5;
    wire _t6 = start;
    wire _t7;
    wire _t3 = _t7;
    WindowSum__N_4 _i0_1 (.clk(clk), .rst(rst), .x(_t4), .sum(_t5));
    rose__D_Sys _i1 (.clk(clk), .rst(rst), .x(_t6), .y(_t7));
    assign sum = _t2;
    assign started = _t3;
endmodule
