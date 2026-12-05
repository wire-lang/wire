`timescale 1ns / 1ns
module delay__N_1__T_u10__D_Sys (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire [9:0] x,
    output wire [9:0] y
);
    reg [9:0] stages;
    wire [9:0] _t1 = stages;
    wire [9:0] _t3 = x;
    always @(posedge clk) begin
        stages <= _t3;
    end
    assign y = _t1;
endmodule
