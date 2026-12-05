`timescale 1ns / 1ps
/* verilator lint_off DECLFILENAME */
/* verilator lint_off UNUSEDPARAM */
/* verilator lint_off UNUSEDSIGNAL */
module PLLE2_BASE #(
    parameter CLKFBOUT_MULT = 5,
    parameter CLKOUT0_DIVIDE = 1,
    parameter BANDWIDTH = "LOW"
) (
    input wire CLKIN1,
    input wire CLKFBIN,
    output wire CLKOUT0,
    output wire CLKFBOUT,
    output wire LOCKED
);
    assign CLKOUT0 = CLKIN1;
    assign CLKFBOUT = CLKIN1;
    assign LOCKED = 1'b1;
endmodule

module dsp_mac #(parameter WIDTH = 18) (
    input wire clk,
    input wire rst,
    input wire signed [WIDTH-1:0] a,
    input wire signed [WIDTH-1:0] b,
    output wire signed [31:0] p
);
    assign p = 32'sd0;
endmodule

module Pad (
    input wire o,
    inout wire io
);
    assign io = o ? 1'b1 : 1'bz;
endmodule
