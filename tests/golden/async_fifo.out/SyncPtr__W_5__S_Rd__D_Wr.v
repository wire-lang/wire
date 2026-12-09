// SyncPtr::<5, Rd, Wr>  (src/root.wire)
`timescale 1ns / 1ns
module SyncPtr__W_5__S_Rd__D_Wr (
    /* verilator lint_off SYNCASYNCNET */
    input wire wclk,
    input wire wrst_n,
    input wire [4:0] ptr,
    output wire [4:0] y
);
    wire Sync2_4_y;
    wire Sync2_3_y;
    wire Sync2_2_y;
    wire Sync2_1_y;
    wire Sync2_0_y;
    wire [4:0] bits = {Sync2_4_y, {Sync2_3_y, {Sync2_2_y, {Sync2_1_y, Sync2_0_y}}}};
    wire Sync2_0_t0 = ptr[0];
    Sync2__S_Rd__D_Wr Sync2_0 (.wclk(wclk), .wrst_n(wrst_n), .x(Sync2_0_t0), .y(Sync2_0_y));
    wire Sync2_1_t0 = ptr[1];
    Sync2__S_Rd__D_Wr Sync2_1 (.wclk(wclk), .wrst_n(wrst_n), .x(Sync2_1_t0), .y(Sync2_1_y));
    wire Sync2_2_t0 = ptr[2];
    Sync2__S_Rd__D_Wr Sync2_2 (.wclk(wclk), .wrst_n(wrst_n), .x(Sync2_2_t0), .y(Sync2_2_y));
    wire Sync2_3_t0 = ptr[3];
    Sync2__S_Rd__D_Wr Sync2_3 (.wclk(wclk), .wrst_n(wrst_n), .x(Sync2_3_t0), .y(Sync2_3_y));
    wire Sync2_4_t0 = ptr[4];
    Sync2__S_Rd__D_Wr Sync2_4 (.wclk(wclk), .wrst_n(wrst_n), .x(Sync2_4_t0), .y(Sync2_4_y));
    assign y = bits;
    /* verilator lint_on SYNCASYNCNET */
endmodule
