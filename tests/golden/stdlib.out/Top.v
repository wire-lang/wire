`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    input wire start,
    output wire [9:0] sum,
    output wire started
);
    wire [9:0] _t5;
    wire _t7;
    WindowSum__N_4 _i0_1 (.clk(clk), .rst(rst), .x(x), .sum(_t5));
    rose__D_Sys _i1 (.clk(clk), .rst(rst), .x(start), .y(_t7));
    assign sum = _t5;
    assign started = _t7;
endmodule
