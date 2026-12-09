// Counter  (chain.wire)
`timescale 1ns / 1ns
module Counter (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] count,
    output wire wrap
);
    reg [3:0] c;
    initial c = 4'd0;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= en ? c + 4'd1 : c;
        end
    end
    assign count = c;
    assign wrap = en & (c == 4'hf);
endmodule
