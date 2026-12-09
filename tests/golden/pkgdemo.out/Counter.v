// Counter  (src/count/slow.wire)
`timescale 1ns / 1ns
module Counter (
    input wire clk,
    input wire rst,
    output wire [3:0] n
);
    reg [3:0] c;
    initial c = 4'd0;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= c + 4'd1;
        end
    end
    assign n = c;
endmodule
