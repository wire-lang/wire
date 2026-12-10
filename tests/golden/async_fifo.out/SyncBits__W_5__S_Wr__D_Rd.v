// SyncBits::<5, Wr, Rd>  (<std>/cdc.wire)
`timescale 1ns / 1ns
module SyncBits__W_5__S_Wr__D_Rd (
    /* verilator lint_off SYNCASYNCNET */
    input wire wclk,
    input wire wrst_n,
    input wire rclk,
    input wire rrst_n,
    input wire [4:0] x,
    output wire [4:0] y
);
    reg [4:0] sent;
    reg [4:0] first;
    reg [4:0] second;
    always @(posedge wclk or negedge wrst_n) begin
        if (!wrst_n) begin
            sent <= 5'd0;
        end else begin
            sent <= x;
        end
    end
    always @(posedge rclk or negedge rrst_n) begin
        if (!rrst_n) begin
            first <= 5'd0;
            second <= 5'd0;
        end else begin
            first <= sent;
            second <= first;
        end
    end
`ifndef SYNTHESIS
    wire stable_0_y;
    stable__T_u5__D_Wr stable_0 (.wclk(wclk), .wrst_n(wrst_n), .x(x), .y(stable_0_y));
    wire [4:0] past_0_y;
    past__N_1__T_u5__D_Wr past_0 (.wclk(wclk), .wrst_n(wrst_n), .x(x), .y(past_0_y));
    wire [4:0] changed = x ^ past_0_y;
    wire _t0 = stable_0_y | ((changed & (changed - 5'd1)) == 5'd0);
    always @(posedge wclk) begin
        if (!(!wrst_n)) begin
            if (!_t0) $error("more than one bit changes between edges");
        end
    end
`endif
    assign y = second;
    /* verilator lint_on SYNCASYNCNET */
endmodule
