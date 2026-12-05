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
    wire _t2 = _t31;
    wire [7:0] _t32;
    wire [7:0] _t3 = _t32;
    wire [3:0] _t36;
    wire [3:0] _t4 = _t36;
    wire _t38;
    wire _t5 = _t38;
    wire _t18;
    wire _t7 = _t18;
    wire _t10;
    wire [1:0] _t14 = {go, _t10};
    wire [1:0] _t11 = _t14;
    wire _t12;
    wire _t6 = _t12;
    wire _t8;
    wire [7:0] _t9;
    wire _t15 = _t8;
    wire [7:0] _t16 = _t9;
    wire _t24;
    wire _t17 = _t24;
    wire _t19;
    wire [7:0] _t20;
    wire _t21 = _t19;
    wire [7:0] _t22 = _t20;
    wire _t30;
    wire _t23 = _t30;
    wire _t25;
    wire [7:0] _t26;
    wire _t27 = _t25;
    wire [7:0] _t28 = _t26;
    wire _t29 = words_ready;
    wire [3:0] _t33 = 4'd1;
    wire [3:0] _t34 = n + _t33;
    wire [3:0] _t35 = n;
    wire [3:0] _t39 = 4'd0;
    wire _t40 = n == _t39;
    wire _t41 = go & _t40;
    wire _t37 = _t41;
    always @(posedge clk) begin
        if (rst) begin
            n <= 4'd0;
        end else begin
            n <= _t34;
        end
    end
    Counter source (.clk(clk), .rst(rst), .en(_t6), .out_ready(_t7), .out_valid(_t8), .out_data(_t9), .last(_t10));
    Mealy__S_4Mode__I_t2_bool_bool__O_bool__step_9mode_step__init_x0__D_Sys sending (.clk(clk), .rst(rst), .x(_t11), .y(_t12));
    Fifo__T_u8__DEPTH_3__D_Sys _i2 (.clk(clk), .rst(rst), .src_valid(_t15), .src_data(_t16), .dst_ready(_t17), .src_ready(_t18), .dst_valid(_t19), .dst_data(_t20));
    Skid__T_u8__D_Sys _i3 (.clk(clk), .rst(rst), .src_valid(_t21), .src_data(_t22), .dst_ready(_t23), .src_ready(_t24), .dst_valid(_t25), .dst_data(_t26));
    AsyncFifo__T_u8__DEPTH_4__W_Sys__R_Pix _i4 (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .src_valid(_t27), .src_data(_t28), .dst_ready(_t29), .src_ready(_t30), .dst_valid(_t31), .dst_data(_t32));
    GrayCount__W_4__S_Sys__D_Pix _i5 (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(_t35), .y(_t36));
    PulseSync__S_Sys__D_Pix _i6 (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(_t37), .y(_t38));
    assign words_valid = _t2;
    assign words_data = _t3;
    assign ticks = _t4;
    assign started = _t5;
endmodule
