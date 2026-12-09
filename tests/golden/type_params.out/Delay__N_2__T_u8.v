// Delay::<2, u<8>>  (type_params.wire)
`timescale 1ns / 1ns
module Delay__N_2__T_u8 (
    input wire clk,
    input wire [7:0] x,
    output wire [7:0] y
);
    reg [7:0] r;
    wire [7:0] Delay_0_y;
    Delay__N_1__T_u8 Delay_0 (.clk(clk), .x(r), .y(Delay_0_y));
    always @(posedge clk) begin
        r <= x;
    end
    assign y = Delay_0_y;
endmodule
