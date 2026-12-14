// AsyncFifo::<8, 4>  (src/root.wire)
`timescale 1ns / 1ns
module AsyncFifo (
    input wire wclk,
    /* verilator lint_off SYNCASYNCNET */
    input wire wrst_n,
    /* verilator lint_on SYNCASYNCNET */
    input wire rclk,
    /* verilator lint_off SYNCASYNCNET */
    input wire rrst_n,
    /* verilator lint_on SYNCASYNCNET */
    input wire winc,
    input wire [7:0] wdata,
    input wire rinc,
    output wire wfull,
    output wire awfull,
    output wire [7:0] rdata,
    output wire rempty,
    output wire arempty
);
    wire [4:0] SyncBits_0_y;
    wire [4:0] w_t0 = SyncBits_0_y ^ 5'h18;
    wire w_stop;
    wire w_near;
    wire [3:0] w_addr;
    wire [4:0] w_ptr;
    Pointer__A_4__RESET_STOP_false__D_Wr w (
        .wclk(wclk),
        .wrst_n(wrst_n),
        .inc(winc),
        .limit(w_t0),
        .stop(w_stop),
        .near(w_near),
        .addr(w_addr),
        .ptr(w_ptr)
    );
    wire [4:0] SyncBits_1_y;
    SyncBits__W_5__S_Wr__D_Rd SyncBits_1 (
        .wclk(wclk),
        .wrst_n(wrst_n),
        .rclk(rclk),
        .rrst_n(rrst_n),
        .x(w_ptr),
        .y(SyncBits_1_y)
    );
    wire r_stop;
    wire r_near;
    wire [3:0] r_addr;
    wire [4:0] r_ptr;
    Pointer__A_4__RESET_STOP_true__D_Rd r (
        .rclk(rclk),
        .rrst_n(rrst_n),
        .inc(rinc),
        .limit(SyncBits_1_y),
        .stop(r_stop),
        .near(r_near),
        .addr(r_addr),
        .ptr(r_ptr)
    );
    SyncBits__W_5__S_Rd__D_Wr SyncBits_0 (
        .wclk(wclk),
        .wrst_n(wrst_n),
        .rclk(rclk),
        .rrst_n(rrst_n),
        .x(r_ptr),
        .y(SyncBits_0_y)
    );
    wire FifoMem_0_t0 = winc & ~w_stop;
    wire [7:0] FifoMem_0_rdata;
    FifoMem FifoMem_0 (
        .wclk(wclk),
        .we(FifoMem_0_t0),
        .waddr(w_addr),
        .wdata(wdata),
        .raddr(r_addr),
        .rdata(FifoMem_0_rdata)
    );
    assign wfull = w_stop;
    assign awfull = w_near;
    assign rdata = FifoMem_0_rdata;
    assign rempty = r_stop;
    assign arempty = r_near;
endmodule
