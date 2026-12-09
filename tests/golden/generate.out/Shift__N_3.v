// Shift::<3>  (generate.wire)
`timescale 1ns / 1ns
module Shift__N_3 (
    input wire clk,
    input wire rst,
    input wire [7:0] d,
    output wire [7:0] q
);
    reg [7:0] r_0;
    initial r_0 = 8'd0;
    reg [7:0] r_1;
    initial r_1 = 8'd0;
    reg [7:0] r_2;
    initial r_2 = 8'd0;
    always @(posedge clk) begin
        if (rst) begin
            r_0 <= 8'd0;
            r_1 <= 8'd0;
            r_2 <= 8'd0;
        end else begin
            r_0 <= d;
            r_1 <= r_0;
            r_2 <= r_1;
        end
    end
    assign q = r_2;
endmodule
