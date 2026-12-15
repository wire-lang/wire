// Synchronizer::<Fast, Sys, 2>  (<std>/reset.wire)
`timescale 1ns / 1ns
module Synchronizer (
    input wire fclk,
    input wire raw,
    output wire rst
);
    /* verilator lint_off SYNCASYNCNET */
    (* ASYNC_REG = "TRUE" *) reg [1:0] stages;
    /* verilator lint_on SYNCASYNCNET */
    initial stages = 2'd3;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [1:0] stages_t0 = {rst, 1'b0};
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge fclk or posedge raw) begin
        if (raw) begin
            stages <= 2'd3;
        end else begin
            stages <= {stages[0], stages_t0[0]};
        end
    end
    assign rst = stages[1];
endmodule
