`timescale 1ns / 1ns
module Synchronizer__D_Fast__S_Sys__STAGES_2 (
    input wire fclk,
    input wire raw,
    output wire rst
);
    /* verilator lint_off SYNCASYNCNET */
    reg [1:0] stages;
    initial stages = 2'd3;
    wire _t9 = stages[1];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [1:0] _t5 = {_t9, 1'b0};
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge fclk or posedge raw) begin
        if (raw) begin
            stages <= 2'd3;
        end else begin
            stages <= {stages[0], _t5[0]};
        end
    end
    assign rst = _t9;
    /* verilator lint_on SYNCASYNCNET */
endmodule
