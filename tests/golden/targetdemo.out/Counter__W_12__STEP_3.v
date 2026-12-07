`timescale 1ns / 1ns
module Counter__W_12__STEP_3 (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [11:0] count
);
    reg [11:0] c;
    initial c = 12'd0;
    always @(posedge clk) begin
        if (rst) begin
            c <= 12'd0;
        end else begin
            c <= en ? c + 12'd3 : c;
        end
    end
    assign count = c;
endmodule
