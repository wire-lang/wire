// Delay::<1, bool>  (type_params.wire)
`timescale 1ns / 1ns
module Delay__N_1__T_bool (
    input wire clk,
    input wire x,
    output wire y
);
    reg r;
    always @(posedge clk) begin
        r <= x;
    end
    assign y = r;
endmodule
