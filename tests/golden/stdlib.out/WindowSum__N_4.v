`timescale 1ns / 1ns
module WindowSum__N_4 (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    output wire [9:0] sum
);
    wire [9:0] _t21;
    wire [9:0] _t18;
    wire [9:0] _t15;
    wire [9:0] _t10 = {2'd0, x};
    wire [9:0] _t12;
    wire [39:0] taps = {_t21, {_t18, {_t15, _t12}}};
    delay__N_0__T_u10__D_Sys _i0 (.x(_t10), .y(_t12));
    delay__N_1__T_u10__D_Sys _i1 (.clk(clk), .rst(rst), .x(_t10), .y(_t15));
    delay__N_2__T_u10__D_Sys _i2 (.clk(clk), .rst(rst), .x(_t10), .y(_t18));
    delay__N_3__T_u10__D_Sys _i3 (.clk(clk), .rst(rst), .x(_t10), .y(_t21));
    assign sum = taps[9:0] + taps[19:10] + taps[29:20] + taps[39:30];
endmodule
