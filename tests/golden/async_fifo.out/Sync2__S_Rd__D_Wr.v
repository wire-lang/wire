// Sync2::<Rd, Wr>  (<std>/cdc.wire)
`timescale 1ns / 1ns
module Sync2__S_Rd__D_Wr (
    /* verilator lint_off SYNCASYNCNET */
    input wire wclk,
    input wire wrst_n,
    input wire x,
    output wire y
);
    reg first;
    reg second;
    always @(posedge wclk or negedge wrst_n) begin
        if (!wrst_n) begin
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
