`timescale 1ns / 1ns
module inc__T_u17 (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire [16:0] x,
    output wire [16:0] out
);
    reg [16:0] x_s1;
    wire [16:0] _t3 = 17'd1;
    wire [16:0] _t4 = x_s1 + _t3;
    wire [16:0] _t1 = _t4;
    always @(posedge clk) begin
        x_s1 <= x;
    end
    assign out = _t1;
endmodule
