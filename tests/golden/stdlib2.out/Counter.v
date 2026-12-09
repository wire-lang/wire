// Counter  (stdlib2.wire)
`timescale 1ns / 1ns
module Counter (
    input wire clk,
    input wire rst,
    input wire en,
    input wire out_ready,
    output wire out_valid,
    output wire [7:0] out_data,
    output wire last
);
    reg [7:0] n;
    initial n = 8'd0;
    always @(posedge clk) begin
        if (rst) begin
            n <= 8'd0;
        end else begin
            n <= en & out_ready ? n + 8'd1 : n;
        end
    end
    assign out_valid = en;
    assign out_data = n;
    assign last = (n[2:0] == 3'd7) & out_ready;
endmodule
