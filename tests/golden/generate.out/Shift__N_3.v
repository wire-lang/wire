`timescale 1ns / 1ns
module Shift__N_3 (
    input wire clk,
    input wire rst,
    input wire [7:0] d,
    output wire [7:0] q
);
    reg [7:0] r_0;
    initial r_0 = 8'd0;
    reg [7:0] r_1;
    initial r_1 = 8'd0;
    reg [7:0] r_2;
    initial r_2 = 8'd0;
    wire [7:0] _t6 = r_2;
    wire [7:0] _t1 = _t6;
    wire [7:0] _t5 = r_1;
    wire [7:0] _t4 = r_0;
    wire [7:0] _t3 = d;
    wire [15:0] _t7 = {_t4, _t3};
    wire [23:0] _t8 = {_t5, _t7};
    wire [31:0] _t9 = {_t6, _t8};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] taps = _t9;
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge clk) begin
        if (rst) begin
            r_0 <= 8'd0;
            r_1 <= 8'd0;
            r_2 <= 8'd0;
        end else begin
            r_0 <= _t3;
            r_1 <= _t4;
            r_2 <= _t5;
        end
    end
    assign q = _t1;
endmodule
