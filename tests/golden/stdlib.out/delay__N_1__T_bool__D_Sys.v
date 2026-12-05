`timescale 1ns / 1ns
module delay__N_1__T_bool__D_Sys (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire x,
    output wire y
);
    reg stages;
    wire _t1 = stages;
    wire _t3 = x;
    always @(posedge clk) begin
        stages <= _t3;
    end
    assign y = _t1;
endmodule
