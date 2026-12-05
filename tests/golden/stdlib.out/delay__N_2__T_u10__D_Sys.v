`timescale 1ns / 1ns
module delay__N_2__T_u10__D_Sys (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire [9:0] x,
    output wire [9:0] y
);
    reg [19:0] stages;
    wire [9:0] _t9 = stages[19:10];
    wire [9:0] _t1 = _t9;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [9:0] _t3 = stages[9:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [9:0] _t4 = x;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [9:0] _t5 = stages[19:10];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [9:0] _t8 = stages[9:0];
    wire [9:0] _t6 = _t8;
    wire [19:0] _t7 = {_t6, _t4};
    always @(posedge clk) begin
        stages <= _t7;
    end
    assign y = _t1;
endmodule
