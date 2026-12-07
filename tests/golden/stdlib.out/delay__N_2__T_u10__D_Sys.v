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
    always @(posedge clk) begin
        stages <= {stages[9:0], x};
    end
    assign y = stages[19:10];
endmodule
