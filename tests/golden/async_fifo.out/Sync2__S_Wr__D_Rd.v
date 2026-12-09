// Sync2::<Wr, Rd>  (<std>/cdc.wire)
`timescale 1ns / 1ns
module Sync2__S_Wr__D_Rd (
    /* verilator lint_off SYNCASYNCNET */
    input wire rclk,
    input wire rrst_n,
    input wire x,
    output wire y
);
    reg first;
    reg second;
    always @(posedge rclk or negedge rrst_n) begin
        if (!rrst_n) begin
            first <= 1'b0;
            second <= 1'b0;
        end else begin
            first <= x;
            second <= first;
        end
    end
    assign y = second;
    /* verilator lint_on SYNCASYNCNET */
endmodule
