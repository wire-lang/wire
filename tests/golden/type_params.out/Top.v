`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] a,
    input wire [7:0] b,
    input wire en,
    output wire [15:0] s,
    output wire [8:0] w,
    output wire [7:0] m,
    output wire [7:0] d,
    output wire e
);
    localparam Maybe_None = 1'b0;
    localparam Maybe_Some = 1'b1;
    wire [15:0] s_t0 = {a, b};
    wire [8:0] mb = en ? {Maybe_Some, a} : {Maybe_None, 8'd0};
    wire mb_tag = mb[8];
    wire [7:0] Delay_0_1_y;
    wire late_y;
    wire [7:0] Delay_0_1_t0 = a + b;
    Delay__N_1__T_bool late (.clk(clk), .rst(rst), .x(en), .y(late_y));
    Delay__N_2__T_u8 Delay_0_1 (.clk(clk), .rst(rst), .x(Delay_0_1_t0), .y(Delay_0_1_y));
    assign s = {s_t0[7:0], s_t0[15:8]};
    assign w = {1'b0, a};
    assign m = mb_tag == Maybe_Some ? mb[7:0] : 8'd7;
    assign d = Delay_0_1_y;
    assign e = late_y;
endmodule
