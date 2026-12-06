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
    wire _t11;
    wire [3:0] _t18;
    wire [7:0] _t30;
    wire _t16;
    wire _t17;
    wire [4:0] _t21;
    wire [4:0] _t23 = _t21 ^ 5'h18;
    wire [3:0] _t12;
    wire [4:0] _t13;
    wire [4:0] _t25;
    wire [4:0] _t19;
    wire _t31 = ~_t10;
    wire _t32 = winc & _t31;
    Pointer__A_4__RESET_STOP_false__D_Wr w (.wclk(wclk), .wrst_n(wrst_n), .inc(winc), .limit(_t23), .stop(_t10), .near(_t11), .addr(_t12), .ptr(_t13));
    Pointer__A_4__RESET_STOP_true__D_Rd r (.rclk(rclk), .rrst_n(rrst_n), .inc(rinc), .limit(_t25), .stop(_t16), .near(_t17), .addr(_t18), .ptr(_t19));
    SyncPtr__W_5__S_Rd__D_Wr _i2_1 (.wclk(wclk), .wrst_n(wrst_n), .ptr(_t19), .y(_t21));
    SyncPtr__W_5__S_Wr__D_Rd _i3_1 (.rclk(rclk), .rrst_n(rrst_n), .ptr(_t13), .y(_t25));
    FifoMem__DSIZE_8__ASIZE_4 _i4 (.wclk(wclk), .wrst_n(wrst_n), .we(_t32), .waddr(_t12), .wdata(wdata), .raddr(_t18), .rdata(_t30));
    assign wfull = _t10;
    assign awfull = _t11;
    assign rdata = _t30;
    assign rempty = _t16;
    assign arempty = _t17;
    /* verilator lint_on SYNCASYNCNET */
endmodule
