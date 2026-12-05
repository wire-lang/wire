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
    wire _t1 = _t9;
    wire _t3 = 1'd0;
    wire _t4 = stages[1];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [1:0] _t5 = {_t4, _t3};
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t6 = stages[0];
    wire _t7 = _t5[0];
    wire [1:0] _t8 = {_t6, _t7};
    always @(posedge fclk or posedge raw) begin
        if (raw) begin
            stages <= 2'd3;
        end else begin
            stages <= _t8;
        end
    end
    assign rst = _t1;
    /* verilator lint_on SYNCASYNCNET */
endmodule
