`timescale 1ns / 1ns
module Delay__N_1__T_u8 (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire [7:0] x,
    output wire [7:0] y
);
    reg [7:0] r;
    wire [7:0] _t1 = r;
    always @(posedge clk) begin
        r <= x;
    end
    assign y = _t1;
endmodule
