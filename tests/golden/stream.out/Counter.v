// Counter  (stream.wire)
`timescale 1ns / 1ns
module Counter (
    input wire clk,
    input wire rst,
    input wire out_ready,
    output wire out_valid,
    output wire [7:0] out_data
);
    reg [7:0] n;
    initial n = 8'd0;
    always @(posedge clk) begin
        if (rst) begin
            n <= 8'd0;
        end else begin
            n <= out_ready ? n + 8'd1 : n;
        end
    end
    assign out_valid = 1'b1;
    assign out_data = n;
endmodule
