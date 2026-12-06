`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire go,
    input wire words_ready,
    output wire words_valid,
    output wire [7:0] words_data,
    output wire [3:0] ticks,
    output wire started
);
    reg [3:0] n;
    initial n = 4'd0;
    wire _t31;
    wire [7:0] _t32;
    wire [3:0] _t36;
    wire _t38;
    wire _t18;
    wire _t10;
    wire [1:0] _t14 = {go, _t10};
    wire _t12;
    wire _t8;
    wire [7:0] _t9;
    wire _t24;
    wire _t19;
    wire [7:0] _t20;
    wire _t30;
    wire _t25;
    wire [7:0] _t26;
    wire [3:0] _t34 = n + 4'd1;
    wire _t40 = n == 4'd0;
    wire _t41 = go & _t40;
    always @(posedge clk) begin
        if (rst) begin
            n <= 4'd0;
        end else begin
            n <= _t34;
        end
    end
    Counter source (.clk(clk), .rst(rst), .en(_t12), .out_ready(_t18), .out_valid(_t8), .out_data(_t9), .last(_t10));
    Mealy__S_4Mode__I_t2_bool_bool__O_bool__step_9mode_step__init_x0__D_Sys sending (.clk(clk), .rst(rst), .x(_t14), .y(_t12));
    Fifo__T_u8__DEPTH_3__D_Sys _i2 (.clk(clk), .rst(rst), .src_valid(_t8), .src_data(_t9), .dst_ready(_t24), .src_ready(_t18), .dst_valid(_t19), .dst_data(_t20));
    Skid__T_u8__D_Sys _i3 (.clk(clk), .rst(rst), .src_valid(_t19), .src_data(_t20), .dst_ready(_t30), .src_ready(_t24), .dst_valid(_t25), .dst_data(_t26));
    AsyncFifo__T_u8__DEPTH_4__W_Sys__R_Pix _i4 (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .src_valid(_t25), .src_data(_t26), .dst_ready(words_ready), .src_ready(_t30), .dst_valid(_t31), .dst_data(_t32));
    GrayCount__W_4__S_Sys__D_Pix _i5 (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(n), .y(_t36));
    PulseSync__S_Sys__D_Pix _i6 (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(_t41), .y(_t38));
    assign words_valid = _t31;
    assign words_data = _t32;
    assign ticks = _t36;
    assign started = _t38;
endmodule
