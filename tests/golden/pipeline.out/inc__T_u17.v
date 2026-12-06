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
    always @(posedge clk) begin
        x_s1 <= x;
    end
    assign out = x_s1 + 17'd1;
endmodule
