`timescale 1ns / 1ns
module Delay__N_1__T_bool (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire x,
    output wire y
);
    reg r;
    wire _t1 = r;
    always @(posedge clk) begin
        r <= x;
    end
    assign y = _t1;
endmodule
