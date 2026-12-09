// delay::<2>  (pipeline.wire)
`timescale 1ns / 1ns
module delay__N_2 (
    input wire clk,
    input wire [7:0] x,
    output wire [7:0] out
);
    reg [7:0] x_s1;
    reg [7:0] x_s2;
    always @(posedge clk) begin
        x_s1 <= x;
        x_s2 <= x_s1;
    end
    assign out = x_s2;
endmodule
