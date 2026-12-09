// Count  (assertions_error.wire)
`timescale 1ns / 1ns
module Count (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] n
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
    assign n = c;
endmodule
