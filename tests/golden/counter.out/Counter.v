// Counter  (counter.wire)
`timescale 1ns / 1ns
module Counter (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [7:0] count
);
    reg [7:0] c;
    initial c = 8'd0;
    always @(posedge clk) begin
        if (rst) begin
            c <= 8'd0;
        end else begin
            c <= en ? c + 8'd1 : c;
        end
    end
    assign count = c;
endmodule
