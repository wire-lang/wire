`timescale 1ns / 1ns
module SyncPtr__W_5__S_Wr__D_Rd (
    input wire rclk,
    input wire rrst_n,
    input wire [4:0] ptr,
    output wire [4:0] y
);
    /* verilator lint_off SYNCASYNCNET */
    wire _t25;
    wire _t22;
    wire _t19;
    wire _t16;
    wire _t13;
    wire [1:0] _t8 = {_t16, _t13};
    wire [2:0] _t9 = {_t19, _t8};
    wire [3:0] _t10 = {_t22, _t9};
    wire [4:0] bits = {_t25, _t10};
    wire _t14 = ptr[0];
    wire _t17 = ptr[1];
    wire _t20 = ptr[2];
    wire _t23 = ptr[3];
    wire _t26 = ptr[4];
    Sync2__S_Wr__D_Rd _i0 (.rclk(rclk), .rrst_n(rrst_n), .x(_t14), .y(_t13));
    Sync2__S_Wr__D_Rd _i1 (.rclk(rclk), .rrst_n(rrst_n), .x(_t17), .y(_t16));
    Sync2__S_Wr__D_Rd _i2 (.rclk(rclk), .rrst_n(rrst_n), .x(_t20), .y(_t19));
    Sync2__S_Wr__D_Rd _i3 (.rclk(rclk), .rrst_n(rrst_n), .x(_t23), .y(_t22));
    Sync2__S_Wr__D_Rd _i4 (.rclk(rclk), .rrst_n(rrst_n), .x(_t26), .y(_t25));
    assign y = bits;
    /* verilator lint_on SYNCASYNCNET */
endmodule
