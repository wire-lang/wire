`timescale 1ns / 1ns
module WindowSum__N_4 (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    output wire [9:0] sum
);
    wire [9:0] delay_3_y;
    wire [9:0] delay_2_y;
    wire [9:0] delay_1_y;
    wire [9:0] delay_0_t0 = {2'd0, x};
    wire [9:0] delay_0_y;
    wire [39:0] taps = {delay_3_y, {delay_2_y, {delay_1_y, delay_0_y}}};
    delay__N_0__T_u10__D_Sys delay_0 (.x(delay_0_t0), .y(delay_0_y));
    delay__N_1__T_u10__D_Sys delay_1 (.clk(clk), .rst(rst), .x(delay_0_t0), .y(delay_1_y));
    delay__N_2__T_u10__D_Sys delay_2 (.clk(clk), .rst(rst), .x(delay_0_t0), .y(delay_2_y));
    delay__N_3__T_u10__D_Sys delay_3 (.clk(clk), .rst(rst), .x(delay_0_t0), .y(delay_3_y));
    assign sum = taps[9:0] + taps[19:10] + taps[29:20] + taps[39:30];
endmodule
