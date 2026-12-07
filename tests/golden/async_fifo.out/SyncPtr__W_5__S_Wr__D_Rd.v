`timescale 1ns / 1ns
module SyncPtr__W_5__S_Wr__D_Rd (
    input wire rclk,
    input wire rrst_n,
    input wire [4:0] ptr,
    output wire [4:0] y
);
    /* verilator lint_off SYNCASYNCNET */
    wire Sync2_4_y;
    wire Sync2_3_y;
    wire Sync2_2_y;
    wire Sync2_1_y;
    wire Sync2_0_y;
    wire [4:0] bits = {Sync2_4_y, {Sync2_3_y, {Sync2_2_y, {Sync2_1_y, Sync2_0_y}}}};
    wire Sync2_0_t0 = ptr[0];
    wire Sync2_1_t0 = ptr[1];
    wire Sync2_2_t0 = ptr[2];
    wire Sync2_3_t0 = ptr[3];
    wire Sync2_4_t0 = ptr[4];
    Sync2__S_Wr__D_Rd Sync2_0 (.rclk(rclk), .rrst_n(rrst_n), .x(Sync2_0_t0), .y(Sync2_0_y));
    Sync2__S_Wr__D_Rd Sync2_1 (.rclk(rclk), .rrst_n(rrst_n), .x(Sync2_1_t0), .y(Sync2_1_y));
    Sync2__S_Wr__D_Rd Sync2_2 (.rclk(rclk), .rrst_n(rrst_n), .x(Sync2_2_t0), .y(Sync2_2_y));
    Sync2__S_Wr__D_Rd Sync2_3 (.rclk(rclk), .rrst_n(rrst_n), .x(Sync2_3_t0), .y(Sync2_3_y));
    Sync2__S_Wr__D_Rd Sync2_4 (.rclk(rclk), .rrst_n(rrst_n), .x(Sync2_4_t0), .y(Sync2_4_y));
    assign y = bits;
    /* verilator lint_on SYNCASYNCNET */
endmodule
