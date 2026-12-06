`timescale 1ns / 1ns
module delay__N_3__T_u10__D_Sys (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire [9:0] x,
    output wire [9:0] y
);
    reg [29:0] stages;
    wire [9:0] _t3 = stages[9:0];
    wire [9:0] _t5 = stages[19:10];
    wire [19:0] _t9 = {_t3, x};
    wire [29:0] _t10 = {_t5, _t9};
    always @(posedge clk) begin
        stages <= _t10;
    end
    assign y = stages[29:20];
endmodule
