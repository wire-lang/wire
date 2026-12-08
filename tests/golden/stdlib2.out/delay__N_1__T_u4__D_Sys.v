`timescale 1ns / 1ns
module delay__N_1__T_u4__D_Sys (
    input wire clk,
    input wire [3:0] x,
    output wire [3:0] y
);
    reg [3:0] stages;
    always @(posedge clk) begin
        stages <= x;
    end
    assign y = stages;
endmodule
