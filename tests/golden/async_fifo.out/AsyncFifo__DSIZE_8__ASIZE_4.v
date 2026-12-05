`timescale 1ns / 1ns
module AsyncFifo__DSIZE_8__ASIZE_4 (
    input wire wclk,
    input wire wrst_n,
    input wire rclk,
    input wire rrst_n,
    input wire winc,
    input wire [7:0] wdata,
    input wire rinc,
    output wire wfull,
    output wire awfull,
    output wire [7:0] rdata,
    output wire rempty,
    output wire arempty
);
    /* verilator lint_off SYNCASYNCNET */
    wire _t10;
    wire _t3 = _t10;
    wire _t11;
    wire _t4 = _t11;
    wire [3:0] _t18;
    wire [3:0] _t29 = _t18;
    wire [7:0] _t30;
    wire [7:0] _t5 = _t30;
    wire _t16;
    wire _t6 = _t16;
    wire _t17;
    wire _t7 = _t17;
    wire _t8 = winc;
    wire [4:0] _t21;
    wire [4:0] _t22 = 5'd24;
    wire [4:0] _t23 = _t21 ^ _t22;
    wire [4:0] _t9 = _t23;
    wire [3:0] _t12;
    wire [4:0] _t13;
    wire _t14 = rinc;
    wire [4:0] _t25;
    wire [4:0] _t15 = _t25;
    wire [4:0] _t19;
    wire [4:0] _t20 = _t19;
    wire [4:0] _t24 = _t13;
    wire _t31 = ~_t10;
    wire _t32 = winc & _t31;
    wire _t26 = _t32;
    wire [3:0] _t27 = _t12;
    wire [7:0] _t28 = wdata;
    Pointer__A_4__RESET_STOP_false__D_Wr w (.wclk(wclk), .wrst_n(wrst_n), .inc(_t8), .limit(_t9), .stop(_t10), .near(_t11), .addr(_t12), .ptr(_t13));
    Pointer__A_4__RESET_STOP_true__D_Rd r (.rclk(rclk), .rrst_n(rrst_n), .inc(_t14), .limit(_t15), .stop(_t16), .near(_t17), .addr(_t18), .ptr(_t19));
    SyncPtr__W_5__S_Rd__D_Wr _i2_1 (.wclk(wclk), .wrst_n(wrst_n), .ptr(_t20), .y(_t21));
    SyncPtr__W_5__S_Wr__D_Rd _i3_1 (.rclk(rclk), .rrst_n(rrst_n), .ptr(_t24), .y(_t25));
    FifoMem__DSIZE_8__ASIZE_4 _i4 (.wclk(wclk), .wrst_n(wrst_n), .we(_t26), .waddr(_t27), .wdata(_t28), .raddr(_t29), .rdata(_t30));
    assign wfull = _t3;
    assign awfull = _t4;
    assign rdata = _t5;
    assign rempty = _t6;
    assign arempty = _t7;
    /* verilator lint_on SYNCASYNCNET */
endmodule
