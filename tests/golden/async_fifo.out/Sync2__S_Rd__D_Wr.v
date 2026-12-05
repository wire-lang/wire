`timescale 1ns / 1ns
module Sync2__S_Rd__D_Wr (
    input wire wclk,
    input wire wrst_n,
    input wire x,
    output wire y
);
    /* verilator lint_off SYNCASYNCNET */
    reg first;
    reg second;
    wire _t1 = second;
    always @(posedge wclk or negedge wrst_n) begin
        if (!wrst_n) begin
            first <= 1'd0;
            second <= 1'd0;
        end else begin
            first <= x;
            second <= first;
        end
    end
    assign y = _t1;
    /* verilator lint_on SYNCASYNCNET */
endmodule
