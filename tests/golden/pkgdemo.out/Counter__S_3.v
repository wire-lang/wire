// Counter::<3>  (src/count.wire)
`timescale 1ns / 1ns
module Counter__S_3 (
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
            c <= c + 4'd3;
        end
    end
    assign n = c;
endmodule
