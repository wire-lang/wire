`timescale 1ns / 1ns
module SyncPtr__W_5__S_Rd__D_Wr (
    input wire wclk,
    input wire wrst_n,
    input wire [4:0] ptr,
    output wire [4:0] y
);
    /* verilator lint_off SYNCASYNCNET */
    wire _t25;
    wire _t7 = _t25;
    wire _t22;
    wire _t6 = _t22;
    wire _t19;
    wire _t5 = _t19;
    wire _t16;
    wire _t4 = _t16;
    wire _t13;
    wire _t3 = _t13;
    wire [1:0] _t8 = {_t4, _t3};
    wire [2:0] _t9 = {_t5, _t8};
    wire [3:0] _t10 = {_t6, _t9};
    wire [4:0] _t11 = {_t7, _t10};
    wire [4:0] bits = _t11;
    wire [4:0] _t1 = bits;
    wire _t14 = ptr[0];
    wire _t12 = _t14;
    wire _t17 = ptr[1];
    wire _t15 = _t17;
    wire _t20 = ptr[2];
    wire _t18 = _t20;
    wire _t23 = ptr[3];
    wire _t21 = _t23;
    wire _t26 = ptr[4];
    wire _t24 = _t26;
    Sync2__S_Rd__D_Wr _i0 (.wclk(wclk), .wrst_n(wrst_n), .x(_t12), .y(_t13));
    Sync2__S_Rd__D_Wr _i1 (.wclk(wclk), .wrst_n(wrst_n), .x(_t15), .y(_t16));
    Sync2__S_Rd__D_Wr _i2 (.wclk(wclk), .wrst_n(wrst_n), .x(_t18), .y(_t19));
    Sync2__S_Rd__D_Wr _i3 (.wclk(wclk), .wrst_n(wrst_n), .x(_t21), .y(_t22));
    Sync2__S_Rd__D_Wr _i4 (.wclk(wclk), .wrst_n(wrst_n), .x(_t24), .y(_t25));
    assign y = _t1;
    /* verilator lint_on SYNCASYNCNET */
endmodule
